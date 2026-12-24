//! A CD writer in memory, strict about the rules a real one enforces and able to fail on cue.
//!
//! It runs in simulated time: every command takes a millisecond, and the laser takes sectors out
//! of the buffer at the configured speed as time passes. For trying out the app, a developer build
//! can make simulated time pass as slowly as real time.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use super::clock::Clock;
use super::commands as mmc;
use super::connection::{CommandError, DataPhase, DriveConnection, SenseData};
use super::cue_sheet::{CueEntry, FORM_LEAD_IN_WITH_TEXT, LEAD_OUT_TRACK};
use super::lead_in::LEAD_IN_SECTOR_BYTES;
use super::source::AUDIO_SECTOR_BYTES;

const COMMAND_TIME: Duration = Duration::from_millis(1);
const LEAD_OUT_TIME: Duration = Duration::from_secs(2);

const LONG_WRITE: SenseData = SenseData::new(2, 0x04, 0x08);
const NO_DISC: SenseData = SenseData::new(2, 0x3A, 0x00);
const INVALID_COMMAND: SenseData = SenseData::new(5, 0x20, 0x00);
const INVALID_ADDRESS: SenseData = SenseData::new(5, 0x21, 0x02);
const INVALID_FIELD: SenseData = SenseData::new(5, 0x26, 0x00);
const WRONG_ORDER: SenseData = SenseData::new(5, 0x2C, 0x00);
pub const LOST_STREAM: SenseData = SenseData::new(3, 0x0C, 0x09);

#[derive(Clone, Default)]
pub struct FakeClock {
    now: Rc<Cell<Duration>>,
    /// Sleeps for real, this many times faster. None: time passes without waiting.
    scale: Option<u32>,
}

impl FakeClock {
    pub fn scaled(scale: u32) -> Self {
        Self {
            scale: Some(scale.max(1)),
            ..Default::default()
        }
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, duration: Duration) {
        self.now.set(self.now.get() + duration);
        if let Some(scale) = self.scale {
            std::thread::sleep(duration / scale);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// Unplugged when asked to write this address.
    DropOutAt(i32),
    /// The write at this address fails, or the first after it.
    WriteFailsAt(i32, SenseData),
    /// The computer is busy for this long before the write at this address arrives.
    HostStallAt(i32, Duration),
    /// The next `times` commands with this opcode fail.
    CommandFails {
        opcode: u8,
        sense: SenseData,
        times: u32,
    },
    /// Refuses this many cue sheets.
    RejectCueSheet(u32),
    /// Accepts the test bit but doesn't set it.
    IgnoresTestBit,
    /// Session-at-once discs stay open until CLOSE SESSION.
    LeavesSessionOpen,
    /// Doesn't know READ BUFFER CAPACITY.
    HidesBuffer,
    /// Describes the disc as written after a test burn, until it is reloaded.
    BelievesTestBurn,
    /// Always claims to have a little data left.
    NeverEmpty,
}

#[derive(Debug, Clone)]
pub struct FakeConfig {
    pub session_at_once: bool,
    pub cd_text: bool,
    pub track_at_once: bool,
    pub test_burn: bool,
    pub underrun_protection: bool,
    pub profile: u16,
    /// `None` for an empty drive; otherwise byte 2 of READ DISC INFORMATION.
    pub disc_status: Option<u8>,
    /// Lead-in start, or `None` for a drive that can't read ATIP.
    pub lead_in_start: Option<(u8, u8, u8)>,
    pub capacity: u32,
    pub sectors_per_second: u32,
    pub buffer_bytes: usize,
    /// Buffer space every sector takes up, if it isn't just the sector's own size.
    pub buffer_slot: Option<usize>,
    pub faults: Vec<Fault>,
}

impl Default for FakeConfig {
    /// A modern drive with a blank 80-minute CD-R in it, at 40x.
    fn default() -> Self {
        Self {
            session_at_once: true,
            cd_text: true,
            track_at_once: true,
            test_burn: true,
            underrun_protection: true,
            profile: 0x0009,
            disc_status: Some(0),
            lead_in_start: Some((97, 26, 66)),
            capacity: 359_849,
            sectors_per_second: 3000,
            buffer_bytes: 2 * 1024 * 1024,
            buffer_slot: None,
            faults: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordedTrack {
    pub start: i32,
    pub audio: Vec<u8>,
    /// The Write Parameters page it was written with.
    pub parameters: Vec<u8>,
}

/// What the drive was told to put on the disc.
#[derive(Debug, Default)]
pub struct Recording {
    pub cue: Vec<CueEntry>,
    pub lead_in: Vec<u8>,
    /// Session-at-once: everything from the start of the first pregap.
    pub audio: Vec<u8>,
    /// Track-at-once.
    pub tracks: Vec<RecordedTrack>,
    /// The laser was on.
    pub burned: bool,
    pub closed: bool,
}

pub struct FakeDrive {
    pub config: FakeConfig,
    pub clock: FakeClock,
    pub recording: Recording,
    /// Every opcode received, in order.
    pub opcodes: Vec<u8>,
    pub calibrations: u32,
    pub speed_set: Option<u16>,
    pub locked: bool,
    pub ejected: bool,
    pub laser_pauses: u32,
    gone: bool,
    parameters: Vec<u8>,
    cue_accepted: bool,
    next_lba: Option<i32>,
    /// Sizes of the sectors waiting in the buffer.
    buffer: VecDeque<usize>,
    buffered_bytes: usize,
    laser_on: bool,
    laser_at: Duration,
    lost_stream: bool,
    busy_until: Duration,
}

impl FakeDrive {
    pub fn new(config: FakeConfig) -> Self {
        Self {
            config,
            clock: FakeClock::default(),
            recording: Recording::default(),
            opcodes: Vec::new(),
            calibrations: 0,
            speed_set: None,
            locked: false,
            ejected: false,
            laser_pauses: 0,
            gone: false,
            parameters: Vec::new(),
            cue_accepted: false,
            next_lba: None,
            buffer: VecDeque::new(),
            buffered_bytes: 0,
            laser_on: false,
            laser_at: Duration::ZERO,
            lost_stream: false,
            busy_until: Duration::ZERO,
        }
    }

    pub fn count(&self, opcode: u8) -> usize {
        self.opcodes.iter().filter(|&&seen| seen == opcode).count()
    }

    fn page(&self) -> &[u8] {
        self.parameters.get(8..).unwrap_or_default()
    }

    fn write_type(&self) -> u8 {
        self.page().get(2).map_or(0, |flags| flags & 0x0F)
    }

    fn test_write(&self) -> bool {
        self.page().get(2).is_some_and(|flags| flags & 0x10 != 0)
    }

    fn has(&self, fault: &Fault) -> bool {
        self.config.faults.contains(fault)
    }

    /// Where the lead-out goes, as announced.
    fn lead_out(&self) -> i32 {
        let [.., m, s, f] = self.recording.cue[self.recording.cue.len() - 1];
        ((i32::from(m) * 60 + i32::from(s)) * 75 + i32::from(f)) - 150
    }

    fn session_complete(&self) -> bool {
        self.cue_accepted && self.next_lba == Some(self.lead_out())
    }

    /// Let the laser catch up with the clock.
    fn run_laser(&mut self) {
        let now = self.clock.now();
        if !self.laser_on {
            self.laser_at = now;
            return;
        }
        let sector_time = Duration::from_secs(1) / self.config.sectors_per_second;
        while now - self.laser_at >= sector_time {
            let Some(size) = self.buffer.pop_front() else {
                self.laser_on = false;
                self.laser_at = now;
                if !self.session_complete() && self.write_type() == 2 {
                    if self.page()[2] & 0x40 != 0 {
                        self.laser_pauses += 1;
                    } else {
                        self.lost_stream = true;
                    }
                }
                return;
            };
            self.buffered_bytes -= size;
            self.laser_at += sector_time;
        }
    }

    /// Time the laser needs for what is in the buffer.
    fn drain_time(&self) -> Duration {
        Duration::from_secs(1) * self.buffer.len() as u32 / self.config.sectors_per_second
            + Duration::from_millis(1)
    }

    fn write(&mut self, cdb: &[u8], data: &[u8]) -> Result<usize, SenseData> {
        let lba = i32::from_be_bytes([cdb[2], cdb[3], cdb[4], cdb[5]]);
        let sectors = usize::from(u16::from_be_bytes([cdb[7], cdb[8]]));
        let session = match self.write_type() {
            2 if self.cue_accepted => true,
            1 => false,
            _ => return Err(WRONG_ORDER),
        };
        if self.next_lba != Some(lba) {
            return Err(INVALID_ADDRESS);
        }
        let end = lba + sectors as i32;
        let in_lead_in = session && lba < -150;
        let size = if in_lead_in {
            LEAD_IN_SECTOR_BYTES
        } else {
            AUDIO_SECTOR_BYTES
        };
        if (in_lead_in && end > -150) || (session && end > self.lead_out()) {
            return Err(INVALID_ADDRESS);
        }
        if sectors == 0 || data.len() != sectors * size {
            return Err(INVALID_FIELD);
        }
        if std::mem::take(&mut self.lost_stream) {
            return Err(LOST_STREAM);
        }
        let slot = self.config.buffer_slot.unwrap_or(size);
        if self.buffered_bytes + sectors * slot > self.config.buffer_bytes {
            return Err(LONG_WRITE);
        }

        self.buffer.extend(std::iter::repeat_n(slot, sectors));
        self.buffered_bytes += sectors * slot;
        if self.buffered_bytes >= self.config.buffer_bytes / 2 {
            self.laser_on = true;
        }
        self.next_lba = Some(end);
        self.recording.burned |= !self.test_write();
        if in_lead_in {
            self.recording.lead_in.extend_from_slice(data);
        } else if session {
            self.recording.audio.extend_from_slice(data);
        } else {
            let new_track = self
                .recording
                .tracks
                .last()
                .is_none_or(|t| t.start + (t.audio.len() / AUDIO_SECTOR_BYTES) as i32 != lba);
            if new_track {
                self.recording.tracks.push(RecordedTrack {
                    start: lba,
                    audio: Vec::new(),
                    parameters: self.page().to_vec(),
                });
            }
            let track = self.recording.tracks.last_mut().unwrap();
            track.audio.extend_from_slice(data);
        }
        Ok(data.len())
    }

    /// Check the cue sheet the way a drive does and get ready for the first write.
    fn accept_cue_sheet(&mut self, data: &[u8]) -> Result<usize, SenseData> {
        let refusals = self.config.faults.iter_mut().find_map(|fault| match fault {
            Fault::RejectCueSheet(times) if *times > 0 => Some(times),
            _ => None,
        });
        if let Some(times) = refusals {
            *times -= 1;
            return Err(INVALID_FIELD);
        }
        if self.write_type() != 2 {
            return Err(WRONG_ORDER);
        }
        let cue: Vec<CueEntry> = data
            .chunks_exact(8)
            .map(|entry| entry.try_into().unwrap())
            .collect();
        let times: Vec<&CueEntry> = cue.iter().filter(|entry| entry[0] & 0x0F == 1).collect();
        let valid = data.len().is_multiple_of(8)
            && times.len() >= 4
            && times[0][1] == 0
            && times[1][1..3] == [1, 0]
            && times[2][1..3] == [1, 1]
            && times[times.len() - 1][1] == LEAD_OUT_TRACK
            && times.windows(2).all(|pair| pair[0][5..] <= pair[1][5..]);
        let with_text = valid && times[0][3] == FORM_LEAD_IN_WITH_TEXT;
        if !valid || (with_text && !self.config.cd_text) {
            return Err(INVALID_FIELD);
        }
        self.next_lba = Some(match self.config.lead_in_start {
            Some(start) if with_text => mmc::lead_in_lba(start).unwrap(),
            _ => -150,
        });
        self.recording.cue = cue;
        self.cue_accepted = true;
        Ok(data.len())
    }

    fn synchronize(&mut self, immediate: bool) -> Result<usize, SenseData> {
        if std::mem::take(&mut self.lost_stream) {
            return Err(LOST_STREAM);
        }
        self.laser_on |= !self.buffer.is_empty();
        let mut done = self.clock.now();
        if !self.buffer.is_empty() {
            done += self.drain_time();
        }
        if self.session_complete() {
            if !self.recording.closed && self.busy_until == Duration::ZERO {
                done += LEAD_OUT_TIME;
            }
            self.recording.closed = !self.has(&Fault::LeavesSessionOpen);
        } else if self.write_type() == 1 && !self.recording.tracks.is_empty() {
            let track = self.recording.tracks.last().unwrap();
            let end = track.start + (track.audio.len() / AUDIO_SECTOR_BYTES) as i32;
            self.next_lba = Some(end + 152);
        }
        self.busy_until = self.busy_until.max(done);
        if !immediate {
            self.clock
                .sleep(self.busy_until.saturating_sub(self.clock.now()));
        }
        Ok(0)
    }

    fn configuration(&self) -> Vec<u8> {
        let config = &self.config;
        let common =
            u8::from(config.underrun_protection) << 6 | u8::from(config.test_burn) << 2 | 0x02;
        let mut features = vec![0x00, 0x1E, 0x0B, 4, 0x03, 0, 0, 0];
        if config.track_at_once {
            features.extend([0x00, 0x2D, 0x0B, 4, common, 0, 0, 0]);
        }
        if config.session_at_once {
            let flags = common | 0x20 | u8::from(config.cd_text);
            features.extend([0x00, 0x2E, 0x07, 4, flags, 0, 0x0C, 0x88]);
        }
        let mut response = (features.len() as u32 + 4).to_be_bytes().to_vec();
        response.extend([0, 0]);
        response.extend(config.profile.to_be_bytes());
        response.extend(features);
        response
    }

    fn disc_information(&self) -> Vec<u8> {
        let mut info = vec![0u8; 34];
        info[1] = 32;
        info[2] = match (self.recording.burned, self.recording.closed) {
            (true, true) => 0x0E,
            (true, false) => 0x05,
            _ if self.next_lba.is_some() && self.has(&Fault::BelievesTestBurn) => 0x05,
            _ => self.config.disc_status.unwrap_or(0),
        };
        info[17..20].fill(0xFF);
        info[21..24].copy_from_slice(&msf(self.config.capacity + 150));
        info
    }

    fn atip(&self) -> Result<Vec<u8>, SenseData> {
        let (m, s, f) = self.config.lead_in_start.ok_or(INVALID_COMMAND)?;
        let mut atip = vec![0u8; 28];
        atip[1] = 26;
        atip[6] = if self.config.profile == 0x000A {
            0xC0
        } else {
            0x80
        };
        atip[8..11].copy_from_slice(&[m, s, f]);
        atip[12..15].copy_from_slice(&msf(self.config.capacity + 150));
        Ok(atip)
    }

    fn write_speeds(&self) -> Vec<u8> {
        let speeds = [7056u32, 4234, 1764];
        let mut response = vec![0u8; 8];
        for speed in speeds {
            let mut descriptor = [0u8; 16];
            descriptor[12..].copy_from_slice(&speed.to_be_bytes());
            response.extend(descriptor);
        }
        response[3] = (response.len() - 4) as u8;
        response
    }

    /// What a command that returns data answers.
    fn answer(&self, opcode: u8) -> Result<Vec<u8>, SenseData> {
        Ok(match opcode {
            mmc::GET_CONFIGURATION => self.configuration(),
            mmc::READ_DISC_INFORMATION => self.disc_information(),
            mmc::READ_TOC_PMA_ATIP => self.atip()?,
            mmc::GET_PERFORMANCE => self.write_speeds(),
            mmc::MODE_SENSE_10 => self.parameters.clone(),
            mmc::READ_TRACK_INFORMATION => {
                let mut info = vec![0u8; mmc::TRACK_INFORMATION_LEN];
                info[7] = 0x01;
                info[12..16].copy_from_slice(&self.next_lba.unwrap_or(0).to_be_bytes());
                info
            }
            mmc::READ_BUFFER_CAPACITY if !self.has(&Fault::HidesBuffer) => {
                let size = self.config.buffer_bytes as u32;
                let left = if self.has(&Fault::NeverEmpty) {
                    4096
                } else {
                    0
                };
                let free = size - left.max(self.buffered_bytes as u32);
                let mut capacity = vec![0, 10, 0, 0];
                capacity.extend(size.to_be_bytes());
                capacity.extend(free.to_be_bytes());
                capacity
            }
            _ => return Err(INVALID_COMMAND),
        })
    }

    fn obey(&mut self, cdb: &[u8], data: &[u8]) -> Result<usize, SenseData> {
        match cdb[0] {
            mmc::TEST_UNIT_READY => {
                if self.clock.now() < self.busy_until {
                    return Err(LONG_WRITE);
                }
            }
            mmc::PREVENT_ALLOW_MEDIUM_REMOVAL => self.locked = cdb[4] & 1 == 1,
            mmc::START_STOP_UNIT => {
                if self.locked {
                    return Err(SenseData::new(5, 0x53, 0x02));
                }
                self.ejected = cdb[4] == 0x02;
            }
            mmc::SET_CD_SPEED => self.speed_set = Some(u16::from_be_bytes([cdb[4], cdb[5]])),
            mmc::SEND_OPC_INFORMATION => self.calibrations += 1,
            mmc::MODE_SELECT_10 => {
                let mut parameters = data.to_vec();
                let write_type = parameters[10] & 0x0F;
                let supported = match write_type {
                    1 => self.config.track_at_once,
                    2 => self.config.session_at_once,
                    _ => false,
                };
                if data.len() != mmc::WRITE_PARAMETERS_LEN || !supported {
                    return Err(INVALID_FIELD);
                }
                if self.has(&Fault::IgnoresTestBit) {
                    parameters[10] &= !0x10;
                }
                self.parameters = parameters;
                self.cue_accepted = false;
                if write_type == 1 && self.recording.tracks.is_empty() {
                    self.next_lba = Some(0);
                }
            }
            mmc::SEND_CUE_SHEET => return self.accept_cue_sheet(data),
            mmc::WRITE_10 => return self.write(cdb, data),
            mmc::SYNCHRONIZE_CACHE => return self.synchronize(cdb[1] & 0x02 != 0),
            mmc::CLOSE_TRACK_SESSION => {
                if self.recording.closed {
                    return Err(SenseData::new(5, 0x72, 0x03));
                }
                self.recording.closed = true;
                self.busy_until = self.clock.now() + LEAD_OUT_TIME;
            }
            _ => return Err(INVALID_COMMAND),
        }
        Ok(0)
    }

    /// Faults that hit this command before the drive looks at it.
    fn strike(&mut self, cdb: &[u8]) -> Result<(), CommandError> {
        let writes_past = |lba: i32| {
            cdb[0] == mmc::WRITE_10 && {
                let start = i32::from_be_bytes([cdb[2], cdb[3], cdb[4], cdb[5]]);
                start + i32::from(u16::from_be_bytes([cdb[7], cdb[8]])) > lba
            }
        };
        let hit = self.config.faults.iter().position(|fault| match fault {
            Fault::DropOutAt(lba) | Fault::WriteFailsAt(lba, _) | Fault::HostStallAt(lba, _) => {
                writes_past(*lba)
            }
            Fault::CommandFails { opcode, times, .. } => *opcode == cdb[0] && *times > 0,
            _ => false,
        });
        let Some(index) = hit else { return Ok(()) };
        if let Fault::CommandFails { sense, times, .. } = &mut self.config.faults[index] {
            *times -= 1;
            return Err(CommandError::Sense(*sense));
        }
        match self.config.faults.remove(index) {
            Fault::DropOutAt(_) => {
                self.gone = true;
                Err(CommandError::Gone)
            }
            Fault::WriteFailsAt(_, sense) => Err(CommandError::Sense(sense)),
            Fault::HostStallAt(_, time) => {
                self.clock.sleep(time);
                self.run_laser();
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl DriveConnection for FakeDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        _timeout: Duration,
    ) -> Result<usize, CommandError> {
        self.opcodes.push(cdb[0]);
        if self.gone {
            return Err(CommandError::Gone);
        }
        self.clock.sleep(COMMAND_TIME);
        self.run_laser();
        self.strike(cdb)?;
        if self.config.disc_status.is_none() && cdb[0] != mmc::GET_CONFIGURATION {
            return Err(CommandError::Sense(NO_DISC));
        }
        match data {
            DataPhase::In(buf) => {
                let answer = self.answer(cdb[0]).map_err(CommandError::Sense)?;
                let length = answer.len().min(buf.len());
                buf[..length].copy_from_slice(&answer[..length]);
                Ok(length)
            }
            DataPhase::Out(data) => self.obey(cdb, data).map_err(CommandError::Sense),
            DataPhase::None => self.obey(cdb, &[]).map_err(CommandError::Sense),
        }
    }
}

fn msf(frames: u32) -> [u8; 3] {
    [
        (frames / 75 / 60) as u8,
        (frames / 75 % 60) as u8,
        (frames % 75) as u8,
    ]
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn a_scaled_clock_waits_for_part_of_the_time() {
        let clock = FakeClock::scaled(100);
        let start = std::time::Instant::now();
        clock.sleep(Duration::from_secs(2));
        assert_eq!(clock.now(), Duration::from_secs(2));
        let waited = start.elapsed();
        assert!(waited >= Duration::from_millis(20), "{waited:?}");
        assert!(waited < Duration::from_millis(500), "{waited:?}");
    }
}
