//! The burn itself, from the first check to the finished disc.

use std::fs::File;
use std::ops::Range;
use std::time::Duration;

use super::capabilities::{self, DriveReport};
use super::commands::{self, WriteParameters, WriteType};
use super::connection::{CommandError, DataPhase, SenseData};
use super::cue_sheet::cue_sheet;
use super::error::{BurnError, BurnErrorCode};
use super::events::{BurnEvent, BurnPhase, Downgrade, DowngradeReason};
use super::lead_in::{LeadInText, LEAD_IN_SECTOR_BYTES};
use super::meter::Meter;
use super::mode::{choose_mode, downgrade, BurnMode};
use super::session::{Cancel, Session};
use super::source::{ReadAhead, AUDIO_SECTOR_BYTES};
use super::{BurnOptions, BurnOutcome, BurnPlan};
use crate::cd::burn::audio::layout::{DiscLayout, RED_BOOK_PREGAP_SECTORS};
use crate::cd::cd_text_encode::{normalize_catalog_number, normalize_isrc, PACK_LEN};
use crate::cd::platform::disc_state::{mmc, RecordingStatus};

const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Setting up the laser can take a while on a slow or worn drive.
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(120);
/// The first write may wait for the laser to get through the lead-in at 1x.
const WRITE_TIMEOUT: Duration = Duration::from_secs(240);
/// Longest a drive may say "busy" without writing anything.
const STALL_LIMIT: Duration = Duration::from_secs(300);
/// Emptying the buffer, writing the lead-out and finalizing, at 1x.
const FLUSH_LIMIT: Duration = Duration::from_secs(600);
/// Longest to believe a drive that says its buffer isn't empty but isn't emptying it either.
const DRAIN_PATIENCE: Duration = Duration::from_secs(10);
const BUSY_WAIT: Duration = Duration::from_millis(20);

/// Address of the first sector after the lead-in: the start of track 1's pregap.
const PROGRAM_START: i32 = -(RED_BOOK_PREGAP_SECTORS as i32);
/// Track-at-once leaves two run-out sectors after a track and puts 2 s before the next.
const TRACK_AT_ONCE_GAP: u32 = 2 + RED_BOOK_PREGAP_SECTORS;
/// Lead-in sectors are tiny, so the transfer limit alone would allow far too many at once.
const LEAD_IN_CHUNK_SECTORS: usize = 128;

pub(super) fn check(session: &mut Session<'_>) -> Result<DriveReport, BurnError> {
    session.wait_ready(Duration::from_secs(60), Cancel::Allowed, true, &mut |_| {
        Ok(())
    })?;
    capabilities::probe(session)
}

/// The plan's codes in the form the drive wants. Invalid ones are left out.
struct Codes {
    catalog_number: Option<String>,
    isrcs: Vec<Option<String>>,
}

impl Codes {
    fn new(plan: &BurnPlan) -> Self {
        Self {
            catalog_number: plan
                .catalog_number
                .as_deref()
                .and_then(normalize_catalog_number)
                // A 12-digit UPC is an EAN with a leading zero.
                .map(|digits| format!("{digits:0>13}")),
            isrcs: plan
                .layout
                .tracks
                .iter()
                .map(|track| track.isrc.as_deref().and_then(normalize_isrc))
                .collect(),
        }
    }
}

pub(super) fn burn(
    session: &mut Session<'_>,
    plan: &BurnPlan,
    options: &BurnOptions,
) -> Result<BurnOutcome, BurnError> {
    let pcm = open_plan(session, plan)?;
    let report = check(session)?;
    let (mode, dropped) = choose_mode(&report, !plan.cd_text_packs.is_empty())
        .map_err(|refusal| session.error(refusal.code, refusal.message))?;
    let mut burn = Burn {
        plan,
        options,
        report,
        codes: Codes::new(plan),
        mode,
        downgrades: Vec::new(),
        fell_back: false,
    };
    if let Some(dropped) = dropped {
        burn.record_downgrade(session, dropped);
    }
    burn.check_mode(session)?;

    // Keep the tray shut for the whole burn, and open it again however the burn ends.
    let _ = session.optional_command(&commands::prevent_removal(true), SETUP_TIMEOUT);
    let result = burn.run(session, pcm);
    if let Err(err) = &result {
        abandon(session, err);
    }
    let _ = session.optional_command(&commands::prevent_removal(false), SETUP_TIMEOUT);
    let reachable = result.as_ref().err().is_none_or(|err| !is_unreachable(err));
    let ejected = options.test_burn && reachable && eject_if_misread(session);

    result.map(|underrun_pauses| BurnOutcome {
        mode: burn.mode,
        test_burn: options.test_burn,
        downgrades: burn.downgrades,
        underrun_pauses,
        ejected,
    })
}

/// Checks that the plan is whole before the drive hears about it, and opens its audio.
fn open_plan(session: &Session<'_>, plan: &BurnPlan) -> Result<File, BurnError> {
    let invalid = |message: String| session.error(BurnErrorCode::InvalidPlan, message);
    if plan.layout.tracks.is_empty() {
        return Err(invalid("There are no tracks to burn.".to_string()));
    }
    if !plan.cd_text_packs.len().is_multiple_of(PACK_LEN) {
        return Err(invalid("The CD-Text is damaged.".to_string()));
    }
    let source = |err: std::io::Error| {
        session.error(
            BurnErrorCode::Source,
            format!("Couldn't read the prepared audio: {err}"),
        )
    };
    let file = File::open(&plan.pcm_path).map_err(source)?;
    let length = file.metadata().map_err(source)?.len();
    if length != plan.layout.total_bytes() {
        return Err(invalid(format!(
            "The prepared audio is {length} bytes long instead of {}.",
            plan.layout.total_bytes()
        )));
    }
    Ok(file)
}

fn is_unreachable(err: &BurnError) -> bool {
    matches!(
        err.code,
        BurnErrorCode::DriveGone | BurnErrorCode::Timeout | BurnErrorCode::DriveReset
    )
}

/// Some drives go on describing the disc as if a test burn had been real, until it is reloaded.
/// The next burn would be refused, so push the disc out. Returns whether it is out.
fn eject_if_misread(session: &mut Session<'_>) -> bool {
    // No answer is no reason to eject.
    let misread = recording_status(session)
        .is_ok_and(|status| status.is_some_and(|status| status != RecordingStatus::Empty));
    misread
        && session
            .command(&commands::eject(), DataPhase::None, SETUP_TIMEOUT)
            .is_ok()
}

/// Let a drive that was already writing wind down, so it can be used again. The burn has failed
/// by now, so nothing that happens here matters.
fn abandon(session: &mut Session<'_>, err: &BurnError) {
    if session.is_writing() && !is_unreachable(err) {
        let _ = session.optional_command(&commands::synchronize_cache(true), SETUP_TIMEOUT);
        let _ = session.wait_ready(Duration::from_secs(60), Cancel::Ignored, true, &mut |_| {
            Ok(())
        });
    }
}

struct Burn<'a> {
    plan: &'a BurnPlan,
    options: &'a BurnOptions,
    report: DriveReport,
    codes: Codes,
    mode: BurnMode,
    downgrades: Vec<Downgrade>,
    fell_back: bool,
}

impl Burn<'_> {
    fn record_downgrade(&mut self, session: &mut Session<'_>, dropped: Downgrade) {
        session.emit(BurnEvent::Downgrade(dropped.clone()));
        self.downgrades.push(dropped);
    }

    /// Refuses what the current mode can't do: a test burn, or a disc this long.
    fn check_mode(&self, session: &Session<'_>) -> Result<(), BurnError> {
        let test_burn = self.mode.support(&self.report).is_some_and(|s| s.test_burn);
        if self.options.test_burn && !test_burn {
            return Err(session.error(
                BurnErrorCode::TestBurnUnsupported,
                "This drive can't do a test burn.",
            ));
        }
        let needed = sectors_needed(self.mode, &self.plan.layout);
        match self.report.disc.capacity_sectors {
            Some(capacity) if needed > capacity => Err(session.error(
                BurnErrorCode::TooLong,
                format!(
                    "The disc holds {} but this burn needs {}.",
                    minutes(capacity),
                    minutes(needed)
                ),
            )),
            _ => Ok(()),
        }
    }

    /// Returns how often the drive had to pause because it ran out of data.
    fn run(&mut self, session: &mut Session<'_>, pcm: File) -> Result<u32, BurnError> {
        session.optional_command(&commands::set_cd_speed(self.options.speed), SETUP_TIMEOUT)?;
        self.set_up_drive(session)?;
        self.calibrate(session)?;
        if self.mode != BurnMode::TrackAtOnce {
            self.announce_session(session)?;
        }
        session.check_cancelled()?;
        match self.mode {
            BurnMode::TrackAtOnce => self.write_tracks(session, pcm),
            _ => self.write_session(session, pcm),
        }
    }

    /// Sends the write parameters. If the drive refuses them for session-at-once, falls back to
    /// track-at-once: session-at-once takes the same parameters with and without CD-Text.
    fn set_up_drive(&mut self, session: &mut Session<'_>) -> Result<(), BurnError> {
        let isrc = match self.mode {
            BurnMode::TrackAtOnce => self.codes.isrcs[0].as_deref(),
            _ => None,
        };
        let Err(rejected) = self.try_write_parameters(session, isrc)? else {
            return Ok(());
        };
        if self.mode == BurnMode::TrackAtOnce || self.report.track_at_once.is_none() {
            return Err(session.fail(&rejected));
        }
        self.fall_back(
            session,
            BurnMode::TrackAtOnce,
            DowngradeReason::ParametersRejected,
            rejected.sense(),
        )
    }

    /// Sends the cue sheet. If the drive refuses it, falls back to the next mode down.
    fn announce_session(&mut self, session: &mut Session<'_>) -> Result<(), BurnError> {
        let Err(rejected) = self.send_cue_sheet(session)? else {
            return Ok(());
        };
        let next = self.mode.next_down(&self.report);
        let (Some(next), false) = (next, self.fell_back) else {
            return Err(BurnError {
                sense: rejected.sense(),
                ..session.error(
                    BurnErrorCode::CueSheetRejected,
                    "The drive refused the track list. Nothing was written to the disc.",
                )
            });
        };
        let reason = DowngradeReason::CueSheetRejected;
        self.fall_back(session, next, reason, rejected.sense())?;
        if next == BurnMode::TrackAtOnce {
            return Ok(());
        }
        self.announce_session(session)
    }

    /// Moves to a lesser mode after the drive refused something it said it could do, and sets the
    /// drive up for it. Happens at most once in a burn, and only while the drive hasn't accepted
    /// any data.
    fn fall_back(
        &mut self,
        session: &mut Session<'_>,
        mode: BurnMode,
        reason: DowngradeReason,
        sense: Option<SenseData>,
    ) -> Result<(), BurnError> {
        let lost_cd_text = self.mode == BurnMode::GaplessWithCdText;
        self.fell_back = true;
        self.mode = mode;
        self.record_downgrade(session, downgrade(mode, lost_cd_text, reason, sense));
        self.check_mode(session)?;
        let isrc = match mode {
            BurnMode::TrackAtOnce => self.codes.isrcs[0].as_deref(),
            _ => None,
        };
        self.set_write_parameters(session, isrc)
    }

    /// The inner error is the drive refusing the cue sheet; anything else ends the burn.
    fn send_cue_sheet(
        &self,
        session: &mut Session<'_>,
    ) -> Result<Result<(), CommandError>, BurnError> {
        let cue = cue_sheet(
            &self.plan.layout,
            self.codes.catalog_number.as_deref(),
            &self.codes.isrcs,
            self.mode == BurnMode::GaplessWithCdText,
        )
        .concat();
        match session.command(
            &commands::send_cue_sheet(cue.len()),
            DataPhase::Out(&cue),
            SETUP_TIMEOUT,
        ) {
            Ok(_) => Ok(Ok(())),
            Err(err) if err.is_rejection() => Ok(Err(err)),
            Err(err) => Err(session.fail(&err)),
        }
    }

    fn set_write_parameters(
        &self,
        session: &mut Session<'_>,
        isrc: Option<&str>,
    ) -> Result<(), BurnError> {
        self.try_write_parameters(session, isrc)?
            .map_err(|rejected| session.fail(&rejected))
    }

    /// The inner error is the drive refusing the parameters; anything else ends the burn.
    fn try_write_parameters(
        &self,
        session: &mut Session<'_>,
        isrc: Option<&str>,
    ) -> Result<Result<(), CommandError>, BurnError> {
        let support = self.mode.support(&self.report).unwrap_or_default();
        let page = WriteParameters {
            write_type: match self.mode {
                BurnMode::TrackAtOnce => WriteType::TrackAtOnce,
                _ => WriteType::SessionAtOnce,
            },
            test_write: self.options.test_burn,
            underrun_protection: support.underrun_protection,
            catalog_number: self.codes.catalog_number.as_deref(),
            isrc,
        }
        .to_bytes();
        match session.command(
            &commands::mode_select(page.len() as u16),
            DataPhase::Out(&page),
            SETUP_TIMEOUT,
        ) {
            Ok(_) => {}
            Err(err) if err.is_rejection() => return Ok(Err(err)),
            Err(err) => return Err(session.fail(&err)),
        }
        if self.options.test_burn {
            self.confirm_laser_off(session)?;
        }
        Ok(Ok(()))
    }

    /// A drive that quietly ignored the test bit would burn the disc for real, so read it back.
    fn confirm_laser_off(&self, session: &mut Session<'_>) -> Result<(), BurnError> {
        let mut buf = [0u8; commands::WRITE_PARAMETERS_LEN + 16];
        let cdb = commands::mode_sense_write_parameters(buf.len() as u16);
        let answer = session.command(&cdb, DataPhase::In(&mut buf), SETUP_TIMEOUT);
        match answer {
            Ok(_) if commands::parse_test_write(&buf) == Some(true) => Ok(()),
            Ok(_) | Err(CommandError::Sense(_)) => Err(session.error(
                BurnErrorCode::TestBurnUnsupported,
                "The drive didn't confirm that its laser is off, so the test burn was stopped.",
            )),
            Err(err) => Err(session.fail(&err)),
        }
    }

    /// Calibrates the laser on the disc's test area. Skipped for test burns, which must leave
    /// the disc as it was. Drives that don't know the command calibrate on the first write.
    fn calibrate(&self, session: &mut Session<'_>) -> Result<(), BurnError> {
        if self.options.test_burn {
            return Ok(());
        }
        session.enter(BurnPhase::Calibrating);
        session.optional_command(&commands::perform_opc(), CALIBRATION_TIMEOUT)?;
        session.wait_ready(CALIBRATION_TIMEOUT, Cancel::Allowed, false, &mut |_| Ok(()))
    }

    /// Session-at-once: the CD-Text lead-in if there is one, then the whole file.
    fn write_session(&mut self, session: &mut Session<'_>, pcm: File) -> Result<u32, BurnError> {
        let whole_file = 0..self.plan.layout.total_sectors;
        let audio = self.read_ahead(session, pcm, vec![whole_file])?;
        session.enter(BurnPhase::LeadIn);

        let mut meter = self.session_meter();
        if let Some(start) = self.lead_in_start() {
            if let Err(err) = self.write_lead_in(session, &mut meter, &audio, start) {
                let refused = err.sense.is_some_and(|sense| sense.is_rejection());
                if !refused || !meter.nothing_sent() {
                    return Err(err);
                }
                // The drive wouldn't take the first of the CD-Text, so the disc is untouched.
                session.set_sector(None);
                let reason = DowngradeReason::LeadInRejected;
                self.fall_back(session, BurnMode::Gapless, reason, err.sense)?;
                self.announce_session(session)?;
                meter = self.session_meter();
            }
        }
        let mut lba = PROGRAM_START;
        while let Some(chunk) = audio.next().map_err(|err| source_error(session, &err))? {
            self.write(
                session,
                &mut meter,
                &audio,
                lba,
                chunk.sectors(),
                &chunk.data,
            )?;
            lba += chunk.sectors() as i32;
        }
        self.flush(session, &mut meter, true)?;
        self.finish(session)?;
        Ok(meter.pauses())
    }

    /// Where our CD-Text goes, if this burn writes any.
    fn lead_in_start(&self) -> Option<i32> {
        match self.mode {
            BurnMode::GaplessWithCdText => self.report.disc.lead_in_start,
            _ => None,
        }
    }

    fn session_meter(&self) -> Meter {
        let layout = &self.plan.layout;
        let lead_in = self
            .lead_in_start()
            .map_or(0, |start| (PROGRAM_START - start) as u32);
        let track_starts = layout
            .tracks
            .iter()
            .map(|track| track.start_sector - track.pregap_sectors)
            .collect();
        Meter::new(
            lead_in,
            layout.total_sectors,
            track_starts,
            self.options.speed,
        )
    }

    /// Fills the lead-in, from its first sector to track 1's pregap, with the CD-Text.
    fn write_lead_in(
        &self,
        session: &mut Session<'_>,
        meter: &mut Meter,
        audio: &ReadAhead,
        start: i32,
    ) -> Result<(), BurnError> {
        let text = LeadInText::new(&self.plan.cd_text_packs);
        let chunk = LEAD_IN_CHUNK_SECTORS
            .min(session.max_transfer_bytes() / LEAD_IN_SECTOR_BYTES)
            .max(1);
        let mut lba = start;
        while lba < PROGRAM_START {
            let sectors = chunk.min((PROGRAM_START - lba) as usize);
            let data = text.sectors((lba - start) as usize, sectors);
            self.write(session, meter, audio, lba, sectors as u32, &data)?;
            lba += sectors as i32;
        }
        Ok(())
    }

    /// Track-at-once: the drive puts 2 s before every track itself.
    fn write_tracks(&self, session: &mut Session<'_>, pcm: File) -> Result<u32, BurnError> {
        let ranges = track_at_once_ranges(&self.plan.layout);
        let mut track_starts = Vec::with_capacity(ranges.len());
        let mut total = 0;
        for range in &ranges {
            track_starts.push(total);
            total += range.end - range.start;
        }
        let mut meter = Meter::new(0, total, track_starts, self.options.speed);
        let audio = self.read_ahead(session, pcm, ranges.clone())?;

        session.enter(BurnPhase::LeadIn);
        for (index, range) in ranges.iter().enumerate() {
            if index > 0 {
                self.set_write_parameters(session, self.codes.isrcs[index].as_deref())?;
            }
            let mut lba = next_writable(session)?;
            let mut left = range.end - range.start;
            while left > 0 {
                let chunk = audio
                    .next()
                    .map_err(|err| source_error(session, &err))?
                    .ok_or_else(|| source_error(session, "it ended early"))?;
                self.write(
                    session,
                    &mut meter,
                    &audio,
                    lba,
                    chunk.sectors(),
                    &chunk.data,
                )?;
                lba += chunk.sectors() as i32;
                left -= chunk.sectors();
            }
            // Flushing also closes the track.
            self.flush(session, &mut meter, index + 1 == ranges.len())?;
        }
        self.finish(session)?;
        Ok(meter.pauses())
    }

    fn read_ahead(
        &self,
        session: &Session<'_>,
        pcm: File,
        ranges: Vec<Range<u32>>,
    ) -> Result<ReadAhead, BurnError> {
        let chunk = (session.max_transfer_bytes() / AUDIO_SECTOR_BYTES).max(1) as u32;
        let audio = ReadAhead::start(pcm, ranges, chunk);
        audio.fill().map_err(|err| source_error(session, &err))?;
        Ok(audio)
    }

    /// Waits until everything sent is on the disc. In session-at-once mode (and after the last
    /// track otherwise) `last` is set, and the lead-out follows.
    fn flush(
        &self,
        session: &mut Session<'_>,
        meter: &mut Meter,
        last: bool,
    ) -> Result<(), BurnError> {
        let cancel = if last {
            Cancel::Ignored
        } else {
            Cancel::Allowed
        };
        meter.flushing();
        if last {
            session.expect_new_disc();
        }
        // Start flushing without waiting, to be able to follow it. "Busy" means it has started, or
        // will once the drive gets to it, and the blocking flush below makes sure either way.
        let started = session.command(
            &commands::synchronize_cache(true),
            DataPhase::None,
            SETUP_TIMEOUT,
        );
        match started {
            Err(err) if !err.is_rejection() && !err.is_busy() => return Err(session.fail(&err)),
            _ => {}
        }
        let mut moved = (session.clock.now(), meter.written());
        loop {
            let mut tick = |session: &mut Session<'_>| {
                meter.poll(session, 100)?;
                if last && meter.all_written() {
                    session.enter(BurnPhase::LeadOut);
                }
                Ok(())
            };
            session.wait_ready(FLUSH_LIMIT, cancel, false, &mut tick)?;
            // Some drives say they are ready while they are still emptying the buffer.
            tick(session)?;
            let now = session.clock.now();
            if meter.written() > moved.1 {
                moved = (now, meter.written());
            }
            if !meter.still_draining() || now - moved.0 > DRAIN_PATIENCE {
                break;
            }
            session.clock.sleep(Duration::from_millis(250));
        }
        // Ready doesn't prove that the data is on the disc, but this command only returns once it
        // is, and it reports any write error that came too late for the last WRITE.
        let start = session.clock.now();
        while let Err(err) = session.command(
            &commands::synchronize_cache(false),
            DataPhase::None,
            FLUSH_LIMIT,
        ) {
            if !err.is_busy() {
                return Err(session.fail(&err));
            }
            if session.clock.now() - start > FLUSH_LIMIT {
                return Err(session.fail(&CommandError::Timeout));
            }
            session.clock.sleep(BUSY_WAIT);
            session.wait_ready(FLUSH_LIMIT, cancel, false, &mut |_| Ok(()))?;
        }
        meter.flushed(session);
        if last {
            session.enter(BurnPhase::LeadOut);
            session.set_sector(None);
        }
        Ok(())
    }

    /// Closes the disc. Most drives do so at the end of a session-at-once burn by themselves;
    /// track-at-once always needs it.
    fn finish(&self, session: &mut Session<'_>) -> Result<(), BurnError> {
        session.enter(BurnPhase::Finishing);
        // Nothing was written, so there is nothing to close.
        if self.options.test_burn {
            return Ok(());
        }
        // A finished disc is announced as a new one by some drives.
        session.wait_ready(FLUSH_LIMIT, Cancel::Ignored, true, &mut |_| Ok(()))?;
        let needs_closing = self.mode == BurnMode::TrackAtOnce || disc_is_open(session)?;
        if !needs_closing {
            return Ok(());
        }
        match session.command(&commands::close_session(), DataPhase::None, SETUP_TIMEOUT) {
            Ok(_) => {}
            // The session is closed already.
            Err(err) if err.is_rejection() && self.mode != BurnMode::TrackAtOnce => return Ok(()),
            Err(err) => return Err(session.fail(&err)),
        }
        session.wait_ready(FLUSH_LIMIT, Cancel::Ignored, true, &mut |_| Ok(()))
    }
    /// Send one block of data, waiting while the drive's buffer is full.
    ///
    /// The disc counts as spoiled once the drive has taken data, or failed in a way that leaves
    /// that open. A drive that refuses its first write has left the disc alone.
    fn write(
        &self,
        session: &mut Session<'_>,
        meter: &mut Meter,
        audio: &ReadAhead,
        lba: i32,
        sectors: u32,
        data: &[u8],
    ) -> Result<(), BurnError> {
        let laser_on = !self.options.test_burn;
        session.set_sector(Some(lba));
        let cdb = commands::write_10(lba, sectors as u16);
        let mut waiting_since = session.clock.now();
        let mut written = meter.written();
        loop {
            session.check_cancelled()?;
            // Before the write, so the reading shows what our own delay did to the drive's buffer.
            meter.poll(session, audio.percent())?;
            let result = session.command(&cdb, DataPhase::Out(data), WRITE_TIMEOUT);
            let refused = matches!(&result, Err(err) if err.is_rejection());
            let busy = matches!(&result, Err(err) if err.is_busy());
            if !refused {
                session.started_writing();
            }
            let stalled = busy && {
                let now = session.clock.now();
                if meter.written() > written {
                    written = meter.written();
                    waiting_since = now;
                }
                now - waiting_since > STALL_LIMIT
            };
            if busy && !stalled {
                session.clock.sleep(BUSY_WAIT);
                continue;
            }
            if laser_on && !refused {
                session.spoil_disc();
            }
            return match result {
                Ok(_) => {
                    meter.sent(sectors);
                    Ok(())
                }
                Err(_) if stalled => Err(session.fail(&CommandError::Timeout)),
                Err(err) => Err(session.fail(&err)),
            };
        }
    }
}

/// Where the next track goes.
fn next_writable(session: &mut Session<'_>) -> Result<i32, BurnError> {
    let mut buf = [0u8; commands::TRACK_INFORMATION_LEN];
    let cdb = commands::read_next_track_information(buf.len() as u16);
    session
        .command(&cdb, DataPhase::In(&mut buf), SETUP_TIMEOUT)
        .map_err(|err| session.fail(&err))?;
    commands::parse_next_writable(&buf).ok_or_else(|| {
        session.error(
            BurnErrorCode::DriveFault,
            "The drive didn't say where the next track goes.",
        )
    })
}

/// Whether the drive says the disc still needs closing. No answer counts as closed.
fn disc_is_open(session: &mut Session<'_>) -> Result<bool, BurnError> {
    Ok(recording_status(session)? == Some(RecordingStatus::Appendable))
}

/// What the drive says about the disc. `None` when it won't say.
fn recording_status(session: &mut Session<'_>) -> Result<Option<RecordingStatus>, BurnError> {
    let mut buf = [0u8; mmc::DISC_INFORMATION_ALLOC as usize];
    let cdb = mmc::read_disc_information_cdb();
    match session.command(&cdb, DataPhase::In(&mut buf), SETUP_TIMEOUT) {
        Ok(_) => Ok(mmc::parse_disc_information(&buf, None).map(|info| info.status)),
        Err(CommandError::Sense(_)) => Ok(None),
        Err(err) => Err(session.fail(&err)),
    }
}

/// Sectors `layout` takes up on the disc, from the start of track 1 to the lead-out.
pub(in crate::cd::burn) fn sectors_needed(mode: BurnMode, layout: &DiscLayout) -> u32 {
    if mode != BurnMode::TrackAtOnce {
        return layout.total_sectors - RED_BOOK_PREGAP_SECTORS;
    }
    let ranges = track_at_once_ranges(layout);
    let gaps = (ranges.len() as u32 - 1) * TRACK_AT_ONCE_GAP;
    ranges
        .iter()
        .map(|range| range.end - range.start)
        .sum::<u32>()
        + gaps
}

/// The parts of the file each track gets in track-at-once mode, without the pregaps.
///
/// A group starts and ends part-way through a sector, so up to half a sector of its audio can be
/// in the pregap next to it. That sector is kept with the track the audio belongs to.
pub(in crate::cd::burn) fn track_at_once_ranges(layout: &DiscLayout) -> Vec<Range<u32>> {
    let tracks = &layout.tracks;
    tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            let borrows_start = index > 0 && track.pregap_sectors > 0;
            let borrows_end = tracks
                .get(index + 1)
                .is_some_and(|next| next.pregap_sectors > 0);
            let end = track.start_sector + track.length_sectors;
            track.start_sector - u32::from(borrows_start)..end + u32::from(borrows_end)
        })
        .collect()
}

fn source_error(session: &Session<'_>, err: &str) -> BurnError {
    session.error(
        BurnErrorCode::Source,
        format!("Couldn't read the prepared audio: {err}"),
    )
}

pub(in crate::cd::burn) fn minutes(sectors: u32) -> String {
    format!("{}:{:02}", sectors / 75 / 60, sectors / 75 % 60)
}
