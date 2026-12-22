//! Tells whether all of a file's audio came out of the decoder.
//!
//! Playback skips what it can't decode and stops where a file breaks off, which is what a
//! listener wants. A CD can't be burned again, so the burner asks here once a file has ended.
//!
//! A file is damaged when any of these holds:
//!
//! - It gave less audio than its header states, by more than [`TOLERANCE_SECONDS`]. MP3s
//!   without a Xing, Info or VBRI header and bare AAC streams state no length.
//! - Packets between good ones wouldn't decode, for longer than [`TOLERANCE_SECONDS`] in all, or
//!   any packet of a lossless format. Bad ones at the start are normal: an MP3 cut from a longer
//!   one starts with frames that need what was cut off. At the end they are junk, or else the
//!   file is too short.
//! - The timestamps skip some audio, by the same measure.
//! - An Ogg file's last page is cut off. Its length is read from that page, so it can't tell.
//! - It states no length, and gives much less than the library has on record. That length may be a
//!   guess, so this counts only for files with one bitrate throughout, where the guess is good.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use symphonia::core::codecs::{
    CodecType, CODEC_TYPE_AAC, CODEC_TYPE_MP1, CODEC_TYPE_MP2, CODEC_TYPE_MP3,
};
use symphonia::core::formats::Packet;

/// A few packets: encoders don't agree on whether to count the first and last ones. Also one of
/// the usual 4096 or 4608 samples, as Symphonia drops the last of a FLAC with a tag after its end.
const TOLERANCE_SECONDS: f64 = 0.11;
/// How far the library's length may be off: this long, or this share of it if that's longer.
const RECORDED_TOLERANCE_SECONDS: f64 = 1.0;
const RECORDED_TOLERANCE_SHARE: f64 = 0.01;

/// What has come out of a file so far, in ticks of its time base.
pub(super) struct Tally {
    ticks_per_second: f64,
    /// Every sample counts: one bad packet is damage.
    lossless: bool,
    /// How long the file says it is, unless that's only a guess.
    stated: Option<u64>,
    /// MPEG audio has no timestamps; the reader makes them up as it goes.
    has_timestamps: bool,
    decoded: u64,
    undecodable: u64,
    /// Undecodable since the last good packet, so perhaps past the end of the music.
    undecodable_lately: u64,
    skipped: u64,
    next_timestamp: Option<u64>,
    /// How many packets there were of each size in bytes.
    packet_sizes: HashMap<usize, usize>,
    /// Why reading stopped, if it wasn't at the end of the file.
    broke_off: Option<String>,
    cut_off: bool,
}

impl Tally {
    pub fn new(
        path: &Path,
        codec: CodecType,
        ticks_per_second: f64,
        lossless: bool,
        frames: Option<u64>,
    ) -> Self {
        let mpeg = [CODEC_TYPE_MP1, CODEC_TYPE_MP2, CODEC_TYPE_MP3].contains(&codec);
        let stated = frames.filter(|frames| {
            *frames > 0
                && if mpeg {
                    has_length_header(path)
                } else {
                    codec != CODEC_TYPE_AAC || !is_bare_aac(path)
                }
        });
        Self {
            ticks_per_second,
            lossless,
            stated,
            has_timestamps: !mpeg,
            decoded: 0,
            undecodable: 0,
            undecodable_lately: 0,
            skipped: 0,
            next_timestamp: None,
            packet_sizes: HashMap::new(),
            broke_off: None,
            cut_off: ogg_is_cut_off(path),
        }
    }

    /// Call for every packet, with whether it could be decoded.
    pub fn packet(&mut self, packet: &Packet, decoded: bool) {
        *self.packet_sizes.entry(packet.buf().len()).or_default() += 1;
        if self.has_timestamps {
            if let Some(expected) = self.next_timestamp {
                self.skipped += packet.ts().saturating_sub(expected);
            }
            self.next_timestamp = Some(packet.ts() + packet.dur());
        }
        if decoded {
            self.decoded += packet.dur();
            self.undecodable += std::mem::take(&mut self.undecodable_lately);
        } else if self.lossless {
            self.undecodable += packet.dur().max(1);
        } else if self.decoded > 0 {
            self.undecodable_lately += packet.dur();
        }
    }

    /// Whether Symphonia had to guess how long an MPEG audio file is.
    pub fn length_is_guessed(&self) -> bool {
        !self.has_timestamps && self.stated.is_none()
    }

    pub fn broke_off(&mut self, why: impl std::fmt::Display) {
        self.broke_off = Some(why.to_string());
    }

    /// What's wrong with a file that has been decoded to its end, if anything. `complete` when
    /// the decoder stopped by itself because it had all of the music.
    pub fn damage(&self, complete: bool, recorded_seconds: Option<f64>) -> Option<String> {
        let seconds = |ticks: u64| ticks as f64 / self.ticks_per_second;
        let too_long =
            |ticks: u64| ticks > 0 && (self.lossless || seconds(ticks) > TOLERANCE_SECONDS);
        if self.cut_off {
            return Some("it is cut off".to_string());
        }
        if too_long(self.undecodable) {
            let lost = seconds(self.undecodable);
            return Some(format!("{lost:.2} seconds of it can't be decoded"));
        }
        if too_long(self.skipped) {
            let lost = seconds(self.skipped);
            return Some(format!("{lost:.2} seconds of it are missing"));
        }
        if complete {
            return None;
        }
        if let Some(stated) = self.stated {
            // Whatever stopped the reader after that is no music.
            let short = stated.saturating_sub(self.decoded);
            return (seconds(short) > TOLERANCE_SECONDS).then(|| {
                let (decoded, stated) = (seconds(self.decoded), seconds(stated));
                format!("only {decoded:.2} of its {stated:.2} seconds can be read")
            });
        }
        if let Some(why) = &self.broke_off {
            return Some(format!("reading it stopped early: {why}"));
        }
        let recorded = recorded_seconds.filter(|_| self.has_one_bitrate())?;
        let decoded = seconds(self.decoded);
        let tolerance = RECORDED_TOLERANCE_SECONDS.max(recorded * RECORDED_TOLERANCE_SHARE);
        (decoded + tolerance < recorded)
            .then(|| format!("only {decoded:.2} of the expected {recorded:.2} seconds can be read"))
    }

    /// Frames of one bitrate differ by a byte of padding at most (four in layer 1). In damaged
    /// files a few others turn up that aren't really frames.
    fn has_one_bitrate(&self) -> bool {
        let sizes = &self.packet_sizes;
        let Some((usual, _)) = sizes.iter().max_by_key(|(_, count)| **count) else {
            return false;
        };
        let near: usize = sizes
            .iter()
            .filter(|(size, _)| size.abs_diff(*usual) <= 4)
            .map(|(_, count)| count)
            .sum();
        near * 100 >= sizes.values().sum::<usize>() * 98
    }
}

/// Whether an MPEG audio file has a Xing, Info or VBRI header with its length. Without one,
/// Symphonia guesses from the first few frames.
fn has_length_header(path: &Path) -> bool {
    const SEARCH_BYTES: u64 = 64 * 1024;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(path)?;
        let mut start = 0;
        loop {
            let mut tag = [0; 10];
            file.seek(SeekFrom::Start(start))?;
            if file.read_exact(&mut tag).is_err() || &tag[..3] != b"ID3" {
                break;
            }
            let size = tag[6..].iter().fold(0, |size, b| size << 7 | u64::from(*b));
            start += 10 + size;
        }
        file.seek(SeekFrom::Start(start))?;
        let mut head = Vec::new();
        file.take(SEARCH_BYTES).read_to_end(&mut head)?;
        Ok(head)
    };
    let Ok(head) = read() else { return false };
    let has_at = |frame: &[u8], at: usize, tag: &[u8]| frame.get(at..at + 4) == Some(tag);
    (0..head.len().saturating_sub(4)).any(|at| {
        let frame = &head[at..];
        if frame[0] != 0xFF || frame[1] & 0xE0 != 0xE0 {
            return false;
        }
        let xing = |id: &[u8]| {
            // After the header and the side information, whose size depends on the kind of file.
            [9, 17, 32].into_iter().map(|side| 4 + side).any(|at| {
                // The flag for a frame count.
                has_at(frame, at, id) && frame.get(at + 7).is_some_and(|flags| flags & 1 != 0)
            })
        };
        xing(b"Xing") || xing(b"Info") || has_at(frame, 36, b"VBRI")
    })
}

/// AAC that isn't in an MP4 file, so without a table of its packets.
fn is_bare_aac(path: &Path) -> bool {
    let mut head = [0; 8];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok_and(|()| &head[4..] != b"ftyp")
}

/// Whether the last page of an Ogg file is longer than what's left of the file.
fn ogg_is_cut_off(path: &Path) -> bool {
    /// The most a page can be, and a bit.
    const TAIL_BYTES: u64 = 66 * 1024;
    const HEADER_BYTES: usize = 27;
    let read = || -> std::io::Result<Option<Vec<u8>>> {
        let mut file = File::open(path)?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        if &magic != b"OggS" {
            return Ok(None);
        }
        let length = file.seek(SeekFrom::End(0))?;
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok(Some(tail))
    };
    let Ok(Some(tail)) = read() else { return false };
    let Some(start) = tail.windows(4).rposition(|bytes| bytes == b"OggS") else {
        return false;
    };
    let page = &tail[start..];
    let Some(&segments) = page.get(HEADER_BYTES - 1) else {
        return true;
    };
    let body = HEADER_BYTES + usize::from(segments);
    let Some(sizes) = page.get(HEADER_BYTES..body) else {
        return true;
    };
    page.len() < body + sizes.iter().map(|size| usize::from(*size)).sum::<usize>()
}
