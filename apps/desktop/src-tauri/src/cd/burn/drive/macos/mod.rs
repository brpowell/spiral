//! macOS drives, through IOKit's SCSITaskLib.
//!
//! While we own a drive, macOS takes its disc's device node (`/dev/diskN`) away and refuses every
//! other program. The node comes back a few seconds after the drive is released, usually but not
//! necessarily under the same name. Spiral's drive ids are those names, so a claim holds the
//! drive's id in [`session`] until the node is back.

mod iokit;

use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::check_drive;
use crate::cd::burn::writer::commands::{eject, prevent_removal, PREVENT_ALLOW_MEDIUM_REMOVAL};
use crate::cd::burn::writer::connection::{CommandError, DataPhase, DriveConnection, SenseData};
use crate::cd::burn::writer::error::{BurnError, BurnErrorCode, Position};
use crate::cd::burn::writer::events::BurnPhase;
use crate::cd::platform::session::{self, DriveSessionGuard, DriveSessionPhase};
use crate::cd::{monitor, platform, playback};
use iokit::{Completion, Drive, IOReturn, Service, Transfer};

/// USB bridges are only sure to take this much at once.
const MAX_TRANSFER_BYTES: usize = 64 * 1024;
/// How long playback and short reads get to let go of the drive.
const IDLE_WAIT: Duration = Duration::from_secs(5);
/// How long macOS gets to recognize the disc again after a burn.
const DISC_WAIT: Duration = Duration::from_secs(30);

/// Ask what the drive and its disc can do. Others can keep using the drive.
pub fn query_drive(drive_id: &str) -> Result<DriveReport, BurnError> {
    check_drive(&mut SharedDrive(open(drive_id)?))
}

fn failure(code: BurnErrorCode, message: &str) -> BurnError {
    let before_the_burn = Position {
        phase: BurnPhase::Checking,
        sector: None,
        disc_spoiled: false,
    };
    BurnError::new(code, message, before_the_burn)
}

fn open(drive_id: &str) -> Result<Drive, BurnError> {
    let (found, others): (Vec<_>, Vec<_>) = Service::writers()
        .into_iter()
        .partition(|writer| writer.bsd_name().as_deref() == Some(drive_id));
    match found.into_iter().next() {
        Some(writer) => Drive::open(writer).map_err(|error| claim_failure(error, false)),
        None => Err(missing_drive(drive_id, others)),
    }
}

/// Why no CD writer goes by this id. A drive that another program took over has lost its name, so
/// any taken writer is most likely the one.
fn missing_drive(drive_id: &str, writers: Vec<Service>) -> BurnError {
    let taken = writers
        .into_iter()
        .filter(|writer| writer.bsd_name().is_none())
        .any(|writer| Drive::open(writer).is_ok_and(|mut drive| drive.is_taken()));
    if taken {
        claim_failure(iokit::EXCLUSIVE_ACCESS, false)
    } else if platform::optical_drive_connected(drive_id) {
        failure(BurnErrorCode::DriveCantBurn, "This drive can't burn CDs.")
    } else {
        failure(
            BurnErrorCode::DriveGone,
            "The drive was disconnected, or its disc was taken out.",
        )
    }
}

/// Why macOS wouldn't give us the drive.
fn claim_failure(error: IOReturn, disc_mounted: bool) -> BurnError {
    use BurnErrorCode as C;
    match error {
        // Blank discs have nothing to mount.
        iokit::BUSY if disc_mounted => failure(
            C::DiscNotBlank,
            "This disc already has something on it. Insert a blank disc.",
        ),
        iokit::BUSY | iokit::EXCLUSIVE_ACCESS => failure(
            C::DriveInUse,
            "Another app is using the drive. Quit it and try again.",
        ),
        iokit::NO_DEVICE | iokit::NOT_ATTACHED | iokit::OFFLINE => {
            failure(C::DriveGone, "The drive was disconnected.")
        }
        _ => failure(
            C::DriveFault,
            &format!("macOS couldn't open the drive ({error:#x})."),
        ),
    }
}

/// What a finished command means. `present` tells whether the drive is still plugged in.
fn translate(
    completion: &Completion,
    present: impl FnOnce() -> bool,
) -> Result<usize, CommandError> {
    const GOOD: u32 = 0x00;
    const CHECK_CONDITION: u32 = 0x02;
    // Without an answer from the drive, the status says why there is none.
    const TASK_TIMEOUT: u32 = 0x01;
    const PROTOCOL_TIMEOUT: u32 = 0x02;
    const NOT_PRESENT: u32 = 0x04;

    let Completion { result, status, .. } = *completion;
    if result == iokit::SUCCESS && completion.response == iokit::TASK_COMPLETE {
        return match status {
            GOOD => Ok(completion.transferred),
            CHECK_CONDITION => Err(SenseData::parse(&completion.sense).map_or_else(
                || CommandError::Transport("the drive gave no reason for an error".to_string()),
                CommandError::Sense,
            )),
            status => Err(CommandError::Transport(format!(
                "SCSI status {status:#04x}"
            ))),
        };
    }
    let unplugged = match result {
        iokit::NO_DEVICE | iokit::NOT_ATTACHED | iokit::OFFLINE => true,
        iokit::SUCCESS => status == NOT_PRESENT,
        _ => false,
    };
    Err(match (result, status) {
        _ if unplugged || !present() => CommandError::Gone,
        (iokit::TIMEOUT, _) | (iokit::SUCCESS, TASK_TIMEOUT | PROTOCOL_TIMEOUT) => {
            CommandError::Timeout
        }
        (iokit::SUCCESS, _) => {
            CommandError::Transport(format!("command not delivered (status {status:#04x})"))
        }
        (error, _) => CommandError::Transport(format!("IOKit error {error:#x}")),
    })
}

/// A drive we only ask questions, next to macOS and other programs.
struct SharedDrive(Drive);

impl DriveConnection for SharedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        _timeout: Duration,
    ) -> Result<usize, CommandError> {
        let completion = match data {
            DataPhase::None => self.0.query(cdb, &mut []),
            DataPhase::In(buf) => self.0.query(cdb, buf),
            DataPhase::Out(_) => None,
        };
        let completion = completion.ok_or_else(|| {
            CommandError::Transport("this command needs the drive to ourselves".to_string())
        })?;
        translate(&completion, || self.0.service.is_present())
    }
}

/// Keeps the Mac awake, and Spiral at full speed in the background.
struct StayAwake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// An opaque token that NSProcessInfo, which is thread-safe, takes back.
unsafe impl Send for StayAwake {}

impl StayAwake {
    fn new() -> Self {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::IdleSystemSleepDisabled;
        let reason = NSString::from_str("Burning a CD");
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason))
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// A drive nobody else can use until this is dropped.
///
/// Dropping it blocks until macOS sees the disc again, for up to half a minute.
pub struct ClaimedDrive {
    /// What the drive was called when we took it over.
    drive_id: String,
    drive: Drive,
    /// Command data goes through here: IOKit wants it aligned.
    buffer: Vec<u32>,
    tray_locked: bool,
    /// We pushed the disc out, so there is none to wait for.
    ejected: bool,
    _awake: StayAwake,
    /// `None` only while dropping.
    session: Option<DriveSessionGuard>,
}

impl ClaimedDrive {
    /// Stops playback from the drive and takes the drive over. Fails when something else is using
    /// it, or when its disc is mounted, which no blank disc is.
    pub fn claim(drive_id: &str) -> Result<Self, BurnError> {
        let session = reserve(drive_id)?;
        let mut drive = open(drive_id)?;
        let result = drive.obtain_exclusive();
        if result != iokit::SUCCESS {
            let mounted = platform::mounted_volume_path(drive_id).is_some();
            return Err(claim_failure(result, mounted));
        }
        let limit = drive
            .service
            .max_write_bytes()
            .map_or(MAX_TRANSFER_BYTES, |limit| limit.min(MAX_TRANSFER_BYTES));
        Ok(Self {
            drive_id: drive_id.to_string(),
            drive,
            buffer: vec![0; limit.div_ceil(4)],
            tray_locked: false,
            ejected: false,
            _awake: StayAwake::new(),
            session: Some(session),
        })
    }

    /// Gives the drive back and waits for macOS to see its disc again. Returns the drive's id from
    /// then on, or `None` if the disc didn't show up.
    pub fn release(mut self) -> Option<String> {
        self.give_back()
    }

    fn give_back(&mut self) -> Option<String> {
        let session = self.session.take()?;
        // The writer unlocks the tray itself, unless it panicked.
        if self.tray_locked {
            let _ = self.execute(
                &prevent_removal(false),
                DataPhase::None,
                Duration::from_secs(10),
            );
        }
        self.drive.release_exclusive();
        let drive_id = self.wait_for_disc();
        drop(session);
        monitor::disc_rewritten(drive_id.clone().unwrap_or_else(|| self.drive_id.clone()));
        drive_id
    }

    fn wait_for_disc(&self) -> Option<String> {
        let start = Instant::now();
        while !self.ejected && self.drive.service.is_present() && start.elapsed() < DISC_WAIT {
            if let Some(name) = self.drive.service.bsd_name() {
                return Some(name);
            }
            thread::sleep(Duration::from_millis(250));
        }
        None
    }
}

impl Drop for ClaimedDrive {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// Keeps the rest of Spiral off the drive.
fn reserve(drive_id: &str) -> Result<DriveSessionGuard, BurnError> {
    let name = platform::list_drives()
        .unwrap_or_default()
        .into_iter()
        .find(|drive| drive.id == drive_id)
        .map_or_else(|| drive_id.to_string(), |drive| drive.name);
    let start = Instant::now();
    loop {
        playback::stop_for_drive(drive_id);
        let phase = match session::begin_burning(drive_id, &name) {
            Ok(session) => return Ok(session),
            Err(phase) => phase,
        };
        let passing = matches!(
            phase,
            DriveSessionPhase::Playing | DriveSessionPhase::ReadingMetadata
        );
        if !passing || start.elapsed() > IDLE_WAIT {
            return Err(failure(
                BurnErrorCode::DriveInUse,
                "Spiral is still using the drive. Try again when it is done.",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn as_bytes(words: &mut [u32]) -> &mut [u8] {
    // Any bytes make a valid u32, and u8 has no alignment to break.
    unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), size_of_val(words)) }
}

impl DriveConnection for ClaimedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let length = match &data {
            DataPhase::None => 0,
            DataPhase::In(buf) => buf.len(),
            DataPhase::Out(buf) => buf.len(),
        };
        let buffer = as_bytes(&mut self.buffer)
            .get_mut(..length)
            .ok_or_else(|| CommandError::Transport(format!("{length} bytes is too much")))?;
        let transfer = match &data {
            DataPhase::None => Transfer::None,
            DataPhase::In(_) => {
                buffer.fill(0);
                Transfer::In(buffer)
            }
            DataPhase::Out(buf) => {
                buffer.copy_from_slice(buf);
                Transfer::Out(buffer)
            }
        };
        let completion = self
            .drive
            .execute(cdb, transfer, timeout)
            .map_err(|error| {
                // Nothing was sent.
                match error {
                    iokit::NO_DEVICE | iokit::NOT_ATTACHED | iokit::OFFLINE => CommandError::Gone,
                    error => CommandError::Transport(format!("IOKit error {error:#x}")),
                }
            })?;
        if let DataPhase::In(buf) = data {
            buf.copy_from_slice(&as_bytes(&mut self.buffer)[..length]);
        }
        let result = translate(&completion, || self.drive.service.is_present());
        if result.is_ok() && cdb[0] == PREVENT_ALLOW_MEDIUM_REMOVAL {
            self.tray_locked = cdb[4] & 1 != 0;
        }
        self.ejected |= result.is_ok() && cdb == eject();
        result
    }

    fn max_transfer_bytes(&self) -> usize {
        self.buffer.len() * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completion(result: IOReturn, response: u32, status: u32) -> Completion {
        Completion {
            result,
            response,
            status,
            sense: [0; iokit::SENSE_LEN],
            transferred: 12,
        }
    }

    const ANSWERED: u32 = iokit::TASK_COMPLETE;
    const NOT_ANSWERED: u32 = 1;

    #[test]
    fn a_good_command_returns_its_byte_count() {
        let done = completion(iokit::SUCCESS, ANSWERED, 0);
        assert_eq!(translate(&done, || true), Ok(12));
    }

    #[test]
    fn sense_data_comes_through_untouched() {
        let mut failed = completion(iokit::SUCCESS, ANSWERED, 2);
        // Deferred write error, with the "valid" bit set.
        failed.sense[0] = 0xF1;
        failed.sense[2] = 0x03;
        failed.sense[12] = 0x0C;
        failed.sense[13] = 0x09;
        let expected = SenseData {
            key: 3,
            asc: 0x0C,
            ascq: 0x09,
            deferred: true,
        };
        assert_eq!(
            translate(&failed, || true),
            Err(CommandError::Sense(expected))
        );
        failed.sense[0] = 0x70;
        failed.sense[2] = 0x01;
        let recovered = translate(&failed, || true).unwrap_err().sense().unwrap();
        assert!(recovered.is_success());
    }

    #[test]
    fn an_error_without_sense_is_not_mistaken_for_success() {
        let failed = completion(iokit::SUCCESS, ANSWERED, 2);
        assert!(matches!(
            translate(&failed, || true),
            Err(CommandError::Transport(_))
        ));
    }

    #[test]
    fn a_status_means_something_else_when_the_drive_did_not_answer() {
        for status in [1, 2] {
            let late = completion(iokit::SUCCESS, NOT_ANSWERED, status);
            assert_eq!(translate(&late, || true), Err(CommandError::Timeout));
        }
        let late = completion(iokit::TIMEOUT, NOT_ANSWERED, 0xFF);
        assert_eq!(translate(&late, || true), Err(CommandError::Timeout));
    }

    #[test]
    fn an_unplugged_drive_is_gone_however_macos_says_so() {
        for error in [iokit::NO_DEVICE, iokit::NOT_ATTACHED, iokit::OFFLINE] {
            let gone = completion(error, NOT_ANSWERED, 0xFF);
            assert_eq!(translate(&gone, || true), Err(CommandError::Gone));
        }
        let gone = completion(iokit::SUCCESS, NOT_ANSWERED, 4);
        assert_eq!(translate(&gone, || true), Err(CommandError::Gone));
        // A timeout, a failed delivery and an error with no name, all from the unplugging.
        for (result, status) in [
            (iokit::SUCCESS, 1),
            (iokit::SUCCESS, 5),
            (0x1000_0003, 0xFF),
        ] {
            let failed = completion(result, NOT_ANSWERED, status);
            assert_eq!(translate(&failed, || false), Err(CommandError::Gone));
            assert_ne!(translate(&failed, || true), Err(CommandError::Gone));
        }
    }

    #[test]
    fn a_refused_claim_says_why() {
        use BurnErrorCode as C;
        for (error, mounted, code) in [
            (iokit::BUSY, true, C::DiscNotBlank),
            (iokit::BUSY, false, C::DriveInUse),
            (iokit::EXCLUSIVE_ACCESS, false, C::DriveInUse),
            (iokit::NO_DEVICE, false, C::DriveGone),
            (-1, false, C::DriveFault),
        ] {
            let failure = claim_failure(error, mounted);
            assert_eq!(failure.code, code, "{error:#x}");
            assert!(!failure.disc_spoiled);
        }
    }

    #[test]
    fn a_drive_that_isnt_there_is_not_claimed() {
        let id = "disk-that-does-not-exist";
        assert!(ClaimedDrive::claim(id).is_err());
        assert!(!session::is_burning(id), "the reservation is undone");
        session::remove_drive(id);
    }
}
