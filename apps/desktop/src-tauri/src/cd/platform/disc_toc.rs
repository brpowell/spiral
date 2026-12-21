//! Track lengths from the disc's own table of contents, on macOS.
//!
//! DiscRecording states the tracks of a recorded disc 2 sectors short and leaves out a pause before
//! the next track. The I/O registry has the table of contents the system read when the disc was
//! inserted, so asking for it needs neither the drive nor a mounted volume.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSString};

const SECTORS_PER_SECOND: u32 = 75;

/// The response starts with its length and the first and last session.
const HEADER_LEN: usize = 4;
const ENTRY_LEN: usize = 11;
/// The entries that locate tracks and the lead-out, as opposed to other recorder data.
const ADR_POSITION: u8 = 1;
/// Marks the entry that states where a session's lead-out starts.
const POINT_LEAD_OUT: u8 = 0xA2;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOBSDNameMatching(main_port: u32, options: u32, name: *const c_char) -> *mut c_void;
    /// Takes over our reference to `matching`.
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: *const c_void,
        allocator: *const c_void,
        options: u32,
    ) -> *mut c_void;
    fn IOObjectRelease(object: u32) -> i32;
}

/// Sectors from the start of each track to the next one's, or to the end of its session, by track
/// number. Empty when the system has no table of contents for the disc.
pub fn track_sectors(drive_id: &str) -> HashMap<u32, u32> {
    read_toc(drive_id)
        .map(|toc| parse_track_sectors(&toc))
        .unwrap_or_default()
}

/// The disc's READ TOC response, format 2 (every session, addresses as MSF).
fn read_toc(drive_id: &str) -> Option<Vec<u8>> {
    let name = CString::new(drive_id).ok()?;
    let key = NSString::from_str("TOC");
    let value: Option<Retained<AnyObject>> = unsafe {
        let matching = IOBSDNameMatching(0, 0, name.as_ptr());
        if matching.is_null() {
            return None;
        }
        let media = IOServiceGetMatchingService(0, matching);
        if media == 0 {
            return None;
        }
        let value = IORegistryEntryCreateCFProperty(
            media,
            Retained::as_ptr(&key).cast(),
            std::ptr::null(),
            0,
        );
        IOObjectRelease(media);
        Retained::from_raw(value.cast())
    };
    Some(value?.downcast::<NSData>().ok()?.to_vec())
}

fn parse_track_sectors(toc: &[u8]) -> HashMap<u32, u32> {
    let Some((header, entries)) = toc.split_at_checked(HEADER_LEN) else {
        return HashMap::new();
    };
    // The stated length leaves out its own two bytes.
    let stated = usize::from(u16::from_be_bytes([header[0], header[1]])) + 2;
    let entries = &entries[..entries.len().min(stated.saturating_sub(HEADER_LEN))];

    let mut lead_outs = HashMap::new();
    let mut tracks = Vec::new();
    for entry in entries.chunks_exact(ENTRY_LEN) {
        let (session, adr, point) = (entry[0], entry[1] >> 4, entry[3]);
        let [minute, second, frame] = [entry[8], entry[9], entry[10]].map(u32::from);
        let sector = (minute * 60 + second) * SECTORS_PER_SECOND + frame;
        match point {
            _ if adr != ADR_POSITION => {}
            1..=99 => tracks.push((session, u32::from(point), sector)),
            POINT_LEAD_OUT => {
                lead_outs.insert(session, sector);
            }
            _ => {}
        }
    }
    tracks.sort_unstable();

    let mut sectors = HashMap::new();
    for (index, &(session, number, start)) in tracks.iter().enumerate() {
        let end = match tracks.get(index + 1) {
            Some(&(next_session, _, next_start)) if next_session == session => Some(next_start),
            _ => lead_outs.get(&session).copied(),
        };
        if let Some(length) = end
            .and_then(|end| end.checked_sub(start))
            .filter(|&l| l > 0)
        {
            sectors.insert(number, length);
        }
    }
    sectors
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIO: u8 = 0x10;
    const DATA: u8 = 0x14;

    fn toc(entries: &[(u8, u8, u8, u32)]) -> Vec<u8> {
        let length = (2 + entries.len() * ENTRY_LEN) as u16;
        let mut toc = length.to_be_bytes().to_vec();
        toc.extend([1, entries.last().map_or(1, |entry| entry.0)]);
        for &(session, adr_control, point, sector) in entries {
            let seconds = sector / 75;
            let msf = [seconds / 60, seconds % 60, sector % 75].map(|part| part as u8);
            toc.extend([session, adr_control, 0, point, 0, 0, 0, 0]);
            toc.extend(msf);
        }
        toc
    }

    /// What the system had for a CD-R burned by Spiral, with a 2 s pause before track 3.
    const BURNED_DISC: [u8; 70] = [
        0x00, 0x44, 0x01, 0x01, //
        0x01, 0x10, 0x00, 0xA0, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, //
        0x01, 0x10, 0x00, 0xA1, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, //
        0x01, 0x10, 0x00, 0xA2, 0x00, 0x00, 0x00, 0x00, 0x01, 0x27, 0x00, //
        0x01, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, //
        0x01, 0x10, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2A, 0x00, //
        0x01, 0x10, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01, 0x0E, 0x00,
    ];

    #[test]
    fn a_pause_counts_towards_the_track_before_it() {
        assert_eq!(
            parse_track_sectors(&BURNED_DISC),
            HashMap::from([(1, 3000), (2, 2400), (3, 1875)])
        );
    }

    #[test]
    fn the_last_track_ends_at_its_own_sessions_lead_out() {
        // An enhanced CD: audio, then a data session after the usual 11,400 sectors.
        let toc = toc(&[
            (1, AUDIO, POINT_LEAD_OUT, 40_150),
            (1, AUDIO, 1, 150),
            (1, AUDIO, 2, 15_150),
            (2, DATA, POINT_LEAD_OUT, 90_000),
            (2, DATA, 3, 51_550),
        ]);
        let sectors = parse_track_sectors(&toc);
        assert_eq!(sectors[&1], 15_000);
        assert_eq!(sectors[&2], 25_000);
    }

    #[test]
    fn other_entries_and_their_order_do_not_matter() {
        let toc = toc(&[
            (1, AUDIO, 2, 15_150),
            // A recorder's pointer to the next session, which is no position.
            (1, 0x50, 0xB0, 200_000),
            (1, 0x50, 1, 7),
            (1, AUDIO, 1, 150),
            (1, AUDIO, POINT_LEAD_OUT, 40_150),
        ]);
        assert_eq!(
            parse_track_sectors(&toc),
            HashMap::from([(1, 15_000), (2, 25_000)])
        );
    }

    #[test]
    fn tracks_without_a_usable_end_are_left_out() {
        // No lead-out.
        let open = toc(&[(1, AUDIO, 1, 150), (1, AUDIO, 2, 15_150)]);
        assert_eq!(parse_track_sectors(&open), HashMap::from([(1, 15_000)]));
        // The lead-out can't be before the track.
        let backwards = toc(&[(1, AUDIO, POINT_LEAD_OUT, 100), (1, AUDIO, 1, 150)]);
        assert!(parse_track_sectors(&backwards).is_empty());
    }

    #[test]
    fn broken_responses_do_not_panic() {
        for length in 0..BURNED_DISC.len() {
            parse_track_sectors(&BURNED_DISC[..length]);
        }
        assert!(parse_track_sectors(&[0, 0, 1, 1, 1]).is_empty());
    }

    #[test]
    fn a_drive_without_a_disc_has_no_track_lengths() {
        assert!(track_sectors("no-such-disk").is_empty());
        assert!(track_sectors("nul\0byte").is_empty());
    }
}
