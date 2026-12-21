//! Follows the laser: how much is on the disc, how full the buffers are and how fast it goes.

use std::time::Duration;

use super::commands::{self, BUFFER_CAPACITY_LEN};
use super::connection::DataPhase;
use super::error::BurnError;
use super::events::{BurnEvent, BurnPhase};
use super::lead_in::LEAD_IN_SECTOR_BYTES;
use super::session::Session;
use super::source::AUDIO_SECTOR_BYTES;

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const SPEED_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct Meter {
    /// CD-Text lead-in sectors we send.
    lead_in: u32,
    total: u32,
    /// Where each track begins, counted in audio sectors sent.
    track_starts: Vec<u32>,
    requested_speed: Option<u16>,

    sent: u32,
    /// Sectors the drive has taken out of its buffer. Never goes back.
    written: u32,
    reads_buffer: bool,
    /// Bytes still in the drive's buffer at the last poll, if it reports that.
    buffered: Option<u32>,
    drive_percent: Option<u8>,
    /// Bytes a sector takes up in the drive's buffer, as far as we know. Many drives give every
    /// sector a slot of the same size, however little data it brings.
    slot: u32,
    /// The buffer has been filled since the start or the last pause, so empty means trouble.
    armed: bool,
    /// The buffer is being emptied on purpose.
    flushing: bool,
    pauses: u32,
    last_poll: Option<Duration>,
    speed_from: Option<(Duration, u32)>,
}

impl Meter {
    pub fn new(
        lead_in: u32,
        audio: u32,
        track_starts: Vec<u32>,
        requested_speed: Option<u16>,
    ) -> Self {
        Self {
            lead_in,
            total: lead_in + audio,
            track_starts,
            requested_speed,
            sent: 0,
            written: 0,
            reads_buffer: true,
            buffered: None,
            drive_percent: None,
            slot: LEAD_IN_SECTOR_BYTES as u32,
            armed: false,
            flushing: false,
            pauses: 0,
            last_poll: None,
            speed_from: None,
        }
    }

    pub fn sent(&mut self, sectors: u32) {
        self.sent += sectors;
    }

    pub fn pauses(&self) -> u32 {
        self.pauses
    }

    pub fn all_written(&self) -> bool {
        self.written == self.total
    }

    /// The drive reports its buffer, and there is still data in it.
    pub fn still_draining(&self) -> bool {
        self.buffered.is_some_and(|bytes| bytes > 0)
    }

    pub fn written(&self) -> u32 {
        self.written
    }

    /// Ask the drive how it is doing, at most every [`POLL_INTERVAL`]. A drive that can't say is
    /// assumed to write what it is sent.
    ///
    /// Fails on any error but "busy": the drive reports a failed write only once, on whichever
    /// command comes next, and that can be this one.
    pub fn poll(&mut self, session: &mut Session<'_>, our_percent: u8) -> Result<(), BurnError> {
        let now = session.clock.now();
        if self
            .last_poll
            .is_some_and(|last| now - last < POLL_INTERVAL)
        {
            return Ok(());
        }
        self.last_poll = Some(now);
        self.read_buffer(session)?;
        let buffered = self.sectors_buffered();
        self.advance(session, self.sent.saturating_sub(buffered));
        session.emit(BurnEvent::Buffer {
            drive_percent: self.drive_percent,
            our_percent,
            underrun_pauses: self.pauses,
        });
        self.report_speed(session, now);
        Ok(())
    }

    /// Whether the drive hasn't accepted anything yet.
    pub fn nothing_sent(&self) -> bool {
        self.sent == 0
    }

    /// The buffer is about to be emptied on purpose, until [`flushed`](Self::flushed).
    pub fn flushing(&mut self) {
        self.flushing = true;
        self.armed = false;
    }

    /// The drive confirmed that everything it was sent is on the disc.
    pub fn flushed(&mut self, session: &mut Session<'_>) {
        self.buffered = None;
        self.flushing = false;
        self.advance(session, self.sent);
    }

    fn read_buffer(&mut self, session: &mut Session<'_>) -> Result<(), BurnError> {
        if !self.reads_buffer {
            return Ok(());
        }
        let mut buf = [0u8; BUFFER_CAPACITY_LEN];
        let result = session.command(
            &commands::read_buffer_capacity(),
            DataPhase::In(&mut buf),
            Duration::from_secs(20),
        );
        let capacity = match result {
            Ok(_) => commands::parse_buffer_capacity(&buf),
            Err(err) if err.is_busy() => return Ok(()),
            Err(err) if err.is_rejection() => None,
            Err(err) => return Err(session.fail(&err)),
        };
        let Some((size, free)) = capacity else {
            self.reads_buffer = false;
            self.buffered = None;
            self.drive_percent = None;
            return Ok(());
        };
        let used = size - free;
        self.buffered = Some(used);
        self.drive_percent = Some((u64::from(used) * 100 / u64::from(size)) as u8);
        self.learn_slot(used);
        if self.flushing {
            return Ok(());
        }
        if used >= size / 2 {
            self.armed = true;
        } else if self.armed && used < size / 20 && self.sent < self.total {
            // Not quite zero: the write that ended the drought may be in there already.
            self.armed = false;
            self.pauses += 1;
        }
        Ok(())
    }

    /// The drive can't hold more sectors than it was sent, so its readings show how big a slot is
    /// at least. The first ones, before the laser takes anything out, show it exactly.
    fn learn_slot(&mut self, used: u32) {
        const MAX_SLOT: u32 = 4096;
        // Larger audio sectors after small lead-in ones would make the average meaningless.
        let one_size = self.lead_in == 0 || self.sent <= self.lead_in;
        if self.sent > 0 && one_size {
            self.slot = self.slot.max(used / self.sent).min(MAX_SLOT);
        }
    }

    /// Sectors in the drive's buffer. Its tail is audio, what is before that is lead-in.
    fn sectors_buffered(&self) -> u32 {
        let bytes = self.buffered.unwrap_or(0);
        let audio = self.slot.max(AUDIO_SECTOR_BYTES as u32);
        let audio_sent = self.sent.saturating_sub(self.lead_in);
        let whole = bytes.div_ceil(audio);
        if whole <= audio_sent {
            whole
        } else {
            audio_sent + (bytes - audio_sent * audio).div_ceil(self.slot)
        }
    }

    fn advance(&mut self, session: &mut Session<'_>, written: u32) {
        self.written = self.written.max(written);
        let audio = self.written.saturating_sub(self.lead_in);
        if audio > 0 && session.phase() != BurnPhase::LeadOut {
            // Tracks whose first sector is on the disc.
            let number = self.track_starts.partition_point(|&start| start < audio);
            session.enter(BurnPhase::Track {
                number: number as u8,
                of: self.track_starts.len() as u8,
            });
        }
        session.emit(BurnEvent::Progress {
            written: self.written,
            total: self.total,
        });
    }

    fn report_speed(&mut self, session: &mut Session<'_>, now: Duration) {
        let Some((since, from)) = self.speed_from else {
            // Start counting once the laser is moving.
            if self.written > 0 {
                self.speed_from = Some((now, self.written));
            }
            return;
        };
        let elapsed = now - since;
        // Once everything is written the laser is still busy, but not with our sectors.
        if elapsed < SPEED_INTERVAL || self.all_written() {
            return;
        }
        self.speed_from = Some((now, self.written));
        let sectors = f64::from(self.written - from) / elapsed.as_secs_f64();
        session.emit(BurnEvent::Speed {
            requested: self.requested_speed,
            actual: (sectors * AUDIO_SECTOR_BYTES as f64 / 1000.0).round() as u32,
        });
    }
}
