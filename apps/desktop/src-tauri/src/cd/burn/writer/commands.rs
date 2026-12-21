//! MMC command builders and response parsers for writing. Byte layouts follow MMC-3 (T10/1363-D).

use super::connection::SenseData;

pub const TEST_UNIT_READY: u8 = 0x00;
pub const PREVENT_ALLOW_MEDIUM_REMOVAL: u8 = 0x1E;
pub const WRITE_10: u8 = 0x2A;
pub const SYNCHRONIZE_CACHE: u8 = 0x35;
pub const READ_TOC_PMA_ATIP: u8 = 0x43;
pub const GET_CONFIGURATION: u8 = 0x46;
pub const READ_DISC_INFORMATION: u8 = 0x51;
pub const READ_TRACK_INFORMATION: u8 = 0x52;
pub const SEND_OPC_INFORMATION: u8 = 0x54;
pub const MODE_SELECT_10: u8 = 0x55;
pub const MODE_SENSE_10: u8 = 0x5A;
pub const CLOSE_TRACK_SESSION: u8 = 0x5B;
pub const READ_BUFFER_CAPACITY: u8 = 0x5C;
pub const SEND_CUE_SHEET: u8 = 0x5D;
pub const GET_PERFORMANCE: u8 = 0xAC;
pub const SET_CD_SPEED: u8 = 0xBB;

/// Command name for the trace.
pub fn command_name(opcode: u8) -> &'static str {
    match opcode {
        TEST_UNIT_READY => "TEST UNIT READY",
        PREVENT_ALLOW_MEDIUM_REMOVAL => "PREVENT ALLOW MEDIUM REMOVAL",
        WRITE_10 => "WRITE (10)",
        SYNCHRONIZE_CACHE => "SYNCHRONIZE CACHE",
        READ_TOC_PMA_ATIP => "READ TOC/PMA/ATIP",
        GET_CONFIGURATION => "GET CONFIGURATION",
        READ_DISC_INFORMATION => "READ DISC INFORMATION",
        READ_TRACK_INFORMATION => "READ TRACK INFORMATION",
        SEND_OPC_INFORMATION => "SEND OPC INFORMATION",
        MODE_SELECT_10 => "MODE SELECT (10)",
        MODE_SENSE_10 => "MODE SENSE (10)",
        CLOSE_TRACK_SESSION => "CLOSE TRACK/SESSION",
        READ_BUFFER_CAPACITY => "READ BUFFER CAPACITY",
        SEND_CUE_SHEET => "SEND CUE SHEET",
        GET_PERFORMANCE => "GET PERFORMANCE",
        SET_CD_SPEED => "SET CD SPEED",
        _ => "unknown command",
    }
}

/// A 10-byte CDB with a 16-bit length in bytes 7-8, where most MMC commands keep it.
fn cdb10(opcode: u8, length: u16) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode;
    cdb[7..9].copy_from_slice(&length.to_be_bytes());
    cdb
}

pub fn test_unit_ready() -> [u8; 6] {
    [TEST_UNIT_READY, 0, 0, 0, 0, 0]
}

/// Lock or unlock the tray.
pub fn prevent_removal(prevent: bool) -> [u8; 6] {
    [PREVENT_ALLOW_MEDIUM_REMOVAL, 0, 0, 0, u8::from(prevent), 0]
}

/// All features, whether or not they are current.
pub fn get_configuration(allocation: u16) -> [u8; 10] {
    cdb10(GET_CONFIGURATION, allocation)
}

/// READ TOC/PMA/ATIP, format 0100b (ATIP), addresses as MSF.
pub fn read_atip(allocation: u16) -> [u8; 10] {
    let mut cdb = cdb10(READ_TOC_PMA_ATIP, allocation);
    cdb[1] = 0x02;
    cdb[2] = 0x04;
    cdb
}

/// GET PERFORMANCE, type 03h (write speeds).
pub fn get_write_speeds(max_descriptors: u16) -> [u8; 12] {
    let mut cdb = [0u8; 12];
    cdb[0] = GET_PERFORMANCE;
    cdb[8..10].copy_from_slice(&max_descriptors.to_be_bytes());
    cdb[10] = 0x03;
    cdb
}

/// SET CD SPEED in units of 1000 bytes/s; `None` asks for the drive's maximum.
pub fn set_cd_speed(write_speed: Option<u16>) -> [u8; 12] {
    let mut cdb = [0u8; 12];
    cdb[0] = SET_CD_SPEED;
    cdb[2..4].copy_from_slice(&0xFFFFu16.to_be_bytes());
    cdb[4..6].copy_from_slice(&write_speed.unwrap_or(0xFFFF).to_be_bytes());
    cdb
}

/// SEND OPC INFORMATION with DoOpc: calibrate the laser at the current speed.
pub fn perform_opc() -> [u8; 10] {
    let mut cdb = cdb10(SEND_OPC_INFORMATION, 0);
    cdb[1] = 0x01;
    cdb
}

pub fn mode_select(length: u16) -> [u8; 10] {
    let mut cdb = cdb10(MODE_SELECT_10, length);
    cdb[1] = 0x10; // PF: the data is in page format
    cdb
}

/// MODE SENSE for the current Write Parameters page, without block descriptors.
pub fn mode_sense_write_parameters(allocation: u16) -> [u8; 10] {
    let mut cdb = cdb10(MODE_SENSE_10, allocation);
    cdb[1] = 0x08;
    cdb[2] = WRITE_PARAMETERS_PAGE;
    cdb
}

pub fn send_cue_sheet(length: usize) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = SEND_CUE_SHEET;
    cdb[6..9].copy_from_slice(&(length as u32).to_be_bytes()[1..]);
    cdb
}

/// READ TRACK INFORMATION for the "invisible" track, the one that will be written next.
pub fn read_next_track_information(allocation: u16) -> [u8; 10] {
    let mut cdb = cdb10(READ_TRACK_INFORMATION, allocation);
    cdb[1] = 0x01;
    cdb[5] = 0xFF;
    cdb
}

pub fn write_10(lba: i32, blocks: u16) -> [u8; 10] {
    let mut cdb = cdb10(WRITE_10, blocks);
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb
}

/// Buffer capacity in bytes.
pub fn read_buffer_capacity() -> [u8; 10] {
    cdb10(READ_BUFFER_CAPACITY, BUFFER_CAPACITY_LEN as u16)
}

pub fn synchronize_cache(immediate: bool) -> [u8; 10] {
    let mut cdb = cdb10(SYNCHRONIZE_CACHE, 0);
    cdb[1] = if immediate { 0x02 } else { 0 };
    cdb
}

/// CLOSE TRACK/SESSION for the session, returning at once.
pub fn close_session() -> [u8; 10] {
    let mut cdb = cdb10(CLOSE_TRACK_SESSION, 0);
    cdb[1] = 0x01;
    cdb[2] = 0x02;
    cdb
}

pub const BUFFER_CAPACITY_LEN: usize = 12;

/// `(total, free)` bytes of the drive's buffer; `None` if the answer makes no sense.
pub fn parse_buffer_capacity(buf: &[u8]) -> Option<(u32, u32)> {
    let total = be_u32(buf, 4)?;
    let free = be_u32(buf, 8)?;
    (total > 0 && free <= total).then_some((total, free))
}

/// Descriptors of a GET CONFIGURATION response as `(feature code, additional data)`.
pub fn features(buf: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut rest = buf.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let header = rest.get(..4)?;
        let code = u16::from_be_bytes([header[0], header[1]]);
        let data = rest.get(4..4 + usize::from(header[3]))?;
        rest = &rest[4 + data.len()..];
        Some((code, data))
    })
}

/// Length of a whole GET CONFIGURATION response, from its header.
pub fn configuration_length(header: &[u8]) -> Option<usize> {
    Some(be_u32(header, 0)? as usize + 4)
}

/// What the blank disc says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Atip {
    /// Where the lead-in starts, as `(minute, second, frame)`. Also identifies the maker.
    pub lead_in_start: (u8, u8, u8),
    /// Address of the last possible lead-out start, which is the disc's capacity in sectors.
    pub capacity: Option<u32>,
    pub rewritable: bool,
}

pub const ATIP_LEN: usize = 32;

pub fn parse_atip(buf: &[u8]) -> Option<Atip> {
    let lead_in = buf.get(8..11)?;
    let lead_in_start = (lead_in[0], lead_in[1], lead_in[2]);
    lead_in_lba(lead_in_start)?;
    let capacity = buf
        .get(12..15)
        .and_then(|msf| msf_to_frames(msf[0], msf[1], msf[2]))
        .and_then(|frames| frames.checked_sub(150))
        .filter(|&lba| lba > 0);
    Some(Atip {
        lead_in_start,
        capacity,
        rewritable: buf[6] & 0x40 != 0,
    })
}

/// Lead-in start from READ DISC INFORMATION (bytes 17-19), for drives without READ ATIP.
pub fn disc_information_lead_in(buf: &[u8]) -> Option<(u8, u8, u8)> {
    let msf = buf.get(17..20)?;
    let msf = (msf[0], msf[1], msf[2]);
    lead_in_lba(msf).map(|_| msf)
}

/// Lead-in addresses count up to 99:59:74 and wrap to 00:00:00, so they are negative LBAs.
pub fn lead_in_lba((m, s, f): (u8, u8, u8)) -> Option<i32> {
    if !(80..100).contains(&m) {
        return None;
    }
    Some(msf_to_frames(m, s, f)? as i32 - 450_150)
}

fn msf_to_frames(m: u8, s: u8, f: u8) -> Option<u32> {
    (s < 60 && f < 75).then(|| (u32::from(m) * 60 + u32::from(s)) * 75 + u32::from(f))
}

/// Write speeds from GET PERFORMANCE in units of 1000 bytes/s, fastest first.
pub fn parse_write_speeds(buf: &[u8]) -> Vec<u32> {
    let end = be_u32(buf, 0).map_or(0, |length| (length as usize + 4).min(buf.len()));
    let mut speeds: Vec<u32> = buf
        .get(8..end)
        .unwrap_or_default()
        .chunks_exact(16)
        .filter_map(|descriptor| be_u32(descriptor, 12))
        .filter(|&speed| speed > 0)
        .collect();
    speeds.sort_unstable_by(|a, b| b.cmp(a));
    speeds.dedup();
    speeds
}

pub const TRACK_INFORMATION_LEN: usize = 36;

/// Next writable address from READ TRACK INFORMATION, when the drive says it is valid.
pub fn parse_next_writable(buf: &[u8]) -> Option<i32> {
    (buf.get(7)? & 0x01 != 0)
        .then(|| be_u32(buf, 12).map(|lba| lba as i32))
        .flatten()
}

fn be_u32(buf: &[u8], at: usize) -> Option<u32> {
    let bytes = buf.get(at..at + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteType {
    TrackAtOnce = 1,
    SessionAtOnce = 2,
}

/// The fields of the Write Parameters mode page an audio burn sets.
#[derive(Debug, Clone, Copy)]
pub struct WriteParameters<'a> {
    pub write_type: WriteType,
    /// Laser off.
    pub test_write: bool,
    pub underrun_protection: bool,
    /// 13 digits.
    pub catalog_number: Option<&'a str>,
    /// 12 characters. Track-at-once only; session-at-once sends ISRCs in the cue sheet.
    pub isrc: Option<&'a str>,
}

const WRITE_PARAMETERS_PAGE: u8 = 0x05;
const MODE_HEADER_LEN: usize = 8;
const WRITE_PARAMETERS_PAGE_LEN: usize = 52;
pub const WRITE_PARAMETERS_LEN: usize = MODE_HEADER_LEN + WRITE_PARAMETERS_PAGE_LEN;

impl WriteParameters<'_> {
    /// The MODE SELECT data: header, then page 05h. Fields left at zero mean audio with
    /// 2352-byte blocks and "no next session", which makes the drive finalize the disc.
    pub fn to_bytes(self) -> [u8; WRITE_PARAMETERS_LEN] {
        let mut data = [0u8; WRITE_PARAMETERS_LEN];
        let page = &mut data[MODE_HEADER_LEN..];
        page[0] = WRITE_PARAMETERS_PAGE;
        page[1] = (WRITE_PARAMETERS_PAGE_LEN - 2) as u8;
        page[2] = u8::from(self.underrun_protection) << 6
            | u8::from(self.test_write) << 4
            | self.write_type as u8;
        page[14..16].copy_from_slice(&150u16.to_be_bytes()); // audio pause: 2 s
        if let Some(number) = self.catalog_number {
            page[16] = 0x80;
            page[17..30].copy_from_slice(number.as_bytes());
        }
        if let Some(isrc) = self.isrc {
            page[32] = 0x80;
            page[33..45].copy_from_slice(isrc.as_bytes());
        }
        data
    }
}

/// Whether the Write Parameters page a MODE SENSE returned has test write switched on.
pub fn parse_test_write(buf: &[u8]) -> Option<bool> {
    let descriptors = usize::from(u16::from_be_bytes([*buf.get(6)?, *buf.get(7)?]));
    let page = buf.get(MODE_HEADER_LEN + descriptors..)?;
    (page.first()? & 0x3F == WRITE_PARAMETERS_PAGE)
        .then(|| page.get(2).map(|flags| flags & 0x10 != 0))
        .flatten()
}

/// "Parameters changed" says something about the drive, not about the command it interrupted,
/// which was not run and can be sent again.
pub fn is_harmless_attention(sense: &SenseData) -> bool {
    sense.key == 6 && sense.asc == 0x2A && !sense.deferred
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdbs_match_mmc_layout() {
        assert_eq!(
            write_10(-150, 27),
            [0x2A, 0, 0xFF, 0xFF, 0xFF, 0x6A, 0, 0, 27, 0]
        );
        assert_eq!(send_cue_sheet(0x0123), [0x5D, 0, 0, 0, 0, 0, 0, 1, 0x23, 0]);
        assert_eq!(read_atip(32), [0x43, 2, 4, 0, 0, 0, 0, 0, 32, 0]);
        assert_eq!(
            read_next_track_information(36),
            [0x52, 1, 0, 0, 0, 0xFF, 0, 0, 36, 0]
        );
        assert_eq!(close_session(), [0x5B, 1, 2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(synchronize_cache(true)[1], 2);
        assert_eq!(
            set_cd_speed(Some(7056)),
            [0xBB, 0, 0xFF, 0xFF, 0x1B, 0x90, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(get_write_speeds(16)[8..11], [0, 16, 3]);
    }

    #[test]
    fn write_parameters_page() {
        let data = WriteParameters {
            write_type: WriteType::SessionAtOnce,
            test_write: true,
            underrun_protection: true,
            catalog_number: Some("0123456789012"),
            isrc: None,
        }
        .to_bytes();
        assert_eq!(data[..8], [0; 8]);
        assert_eq!(data[8..13], [0x05, 0x32, 0x52, 0, 0]);
        assert_eq!(data[22..24], [0, 150]);
        assert_eq!(data[24], 0x80);
        assert_eq!(&data[25..38], b"0123456789012");
        assert_eq!(data[40], 0);
        assert_eq!(parse_test_write(&data), Some(true));
    }

    #[test]
    fn lead_in_start_is_a_negative_address() {
        assert_eq!(lead_in_lba((97, 26, 65)), Some(-11_635));
        assert_eq!(lead_in_lba((99, 59, 74)), Some(-151));
        assert_eq!(lead_in_lba((0, 0, 0)), None);
        assert_eq!(lead_in_lba((97, 61, 0)), None);
    }

    #[test]
    fn write_speeds_are_unique_and_fastest_first() {
        let mut buf = vec![0u8; 8];
        for speed in [1764u32, 7056, 7056, 0] {
            let mut descriptor = [0u8; 16];
            descriptor[12..].copy_from_slice(&speed.to_be_bytes());
            buf.extend(descriptor);
        }
        let length = (buf.len() - 4) as u32;
        buf[..4].copy_from_slice(&length.to_be_bytes());
        assert_eq!(parse_write_speeds(&buf), [7056, 1764]);
        assert!(parse_write_speeds(&buf[..4]).is_empty());
    }

    #[test]
    fn features_stop_at_a_truncated_descriptor() {
        let mut buf = vec![0u8; 8];
        buf.extend([0x00, 0x2E, 3, 4, 0x27, 0, 0, 0]);
        buf.extend([0x00, 0x2D, 3, 4, 0x07]);
        let found: Vec<_> = features(&buf).collect();
        assert_eq!(found, [(0x2E, &[0x27u8, 0, 0, 0][..])]);
    }

    #[test]
    fn nonsense_buffer_capacity_is_ignored() {
        let mut buf = [0u8; 12];
        assert_eq!(parse_buffer_capacity(&buf), None);
        buf[7] = 10;
        buf[11] = 4;
        assert_eq!(parse_buffer_capacity(&buf), Some((10, 4)));
        buf[11] = 11;
        assert_eq!(parse_buffer_capacity(&buf), None);
    }
}
