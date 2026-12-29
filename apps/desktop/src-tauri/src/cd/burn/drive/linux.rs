//! Linux drives, through `SG_IO` on `/dev/srN`.
//!
//! A claim opens the device exclusively and for writing. Everything that burns, mounts or
//! identifies discs opens it exclusively too, so they stay out of each other's way, and the kernel
//! stops polling the drive for new discs meanwhile. The drive keeps its name throughout.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use super::common::{failure, reserve, IDLE_WAIT};
use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::check_drive;
use crate::cd::burn::writer::commands::{eject, prevent_removal, PREVENT_ALLOW_MEDIUM_REMOVAL};
use crate::cd::burn::writer::connection::{CommandError, DataPhase, DriveConnection, SenseData};
use crate::cd::burn::writer::error::{BurnError, BurnErrorCode};
use crate::cd::monitor;
use crate::cd::platform::linux::normalize_drive_id;
use crate::cd::platform::session::DriveSessionGuard;
use crate::cd::platform::sg_io::{self, Completion};

/// USB bridges are only sure to take this much at once.
const MAX_TRANSFER_BYTES: usize = 64 * 1024;

/// Ask what the drive and its disc can do. Others can keep using the drive.
pub fn query_drive(drive_id: &str) -> Result<DriveReport, BurnError> {
    let id = device_path(drive_id)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&id)
        .map_err(|err| open_failure(&err, false))?;
    check_drive(&mut SharedDrive { id, file })
}

fn device_path(drive_id: &str) -> Result<String, BurnError> {
    normalize_drive_id(drive_id)
        .ok_or_else(|| failure(BurnErrorCode::DriveGone, "There is no such drive."))
}

/// Opens the drive so that nobody else can open it exclusively. Desktops do so for a moment
/// whenever a disc goes in or changes, which is worth waiting for.
fn open_exclusive(id: &str) -> Result<File, BurnError> {
    let start = Instant::now();
    loop {
        // O_NONBLOCK opens the drive whatever is in it.
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_EXCL)
            .open(id);
        let err = match opened {
            Ok(file) => return Ok(file),
            Err(err) => err,
        };
        let mounted =
            fs::read_to_string("/proc/self/mounts").is_ok_and(|mounts| is_mounted(&mounts, id));
        let passing = err.raw_os_error() == Some(libc::EBUSY) && !mounted;
        if !passing || start.elapsed() > IDLE_WAIT {
            return Err(open_failure(&err, mounted));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Whether `/proc/self/mounts` lists this device.
fn is_mounted(mounts: &str, id: &str) -> bool {
    mounts
        .lines()
        .any(|line| line.split(' ').next() == Some(id))
}

/// Why Linux wouldn't give us the drive.
fn open_failure(error: &io::Error, disc_mounted: bool) -> BurnError {
    use BurnErrorCode as C;
    match error.raw_os_error() {
        // Blank discs have nothing to mount.
        Some(libc::EBUSY) if disc_mounted => failure(
            C::DiscNotBlank,
            "This disc already has something on it. Insert a blank disc.",
        ),
        Some(libc::EBUSY) => failure(
            C::DriveInUse,
            "Another app is using the drive. Quit it and try again.",
        ),
        Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => {
            failure(C::DriveGone, "The drive was disconnected.")
        }
        Some(libc::EROFS) => failure(C::DriveCantBurn, "This drive can't burn CDs."),
        Some(libc::EACCES | libc::EPERM) => failure(
            C::DriveFault,
            "Your user account isn't allowed to write to the drive.",
        ),
        _ => failure(
            C::DriveFault,
            &format!("Linux couldn't open the drive ({error})."),
        ),
    }
}

fn is_present(id: &str) -> bool {
    sysfs(id).exists()
}

/// The device's folder in sysfs, which goes away with the drive.
fn sysfs(id: &str) -> PathBuf {
    PathBuf::from("/sys/class/block").join(id.trim_start_matches("/dev/"))
}

fn max_transfer_bytes(id: &str) -> usize {
    fs::read_to_string(sysfs(id).join("queue/max_hw_sectors_kb"))
        .ok()
        .and_then(|limit| limit.trim().parse::<usize>().ok())
        .filter(|&kilobytes| kilobytes > 0)
        .map_or(MAX_TRANSFER_BYTES, |kilobytes| {
            MAX_TRANSFER_BYTES.min(kilobytes.saturating_mul(1024))
        })
}

fn send(
    id: &str,
    file: &File,
    cdb: &[u8],
    data: DataPhase<'_>,
    timeout: Duration,
) -> Result<usize, CommandError> {
    let present = || is_present(id);
    match sg_io::send(file.as_raw_fd(), cdb, data, timeout) {
        Ok(completion) => translate(&completion, present),
        Err(err) => Err(translate_refusal(&err, present)),
    }
}

/// Why the kernel didn't take a command. `present` tells whether the drive is still plugged in.
fn translate_refusal(error: &io::Error, present: impl FnOnce() -> bool) -> CommandError {
    match error.raw_os_error() {
        Some(libc::ENODEV | libc::ENXIO) => CommandError::Gone,
        _ if !present() => CommandError::Gone,
        _ => CommandError::Transport(format!("SG_IO: {error}")),
    }
}

/// What a finished command means. `present` tells whether the drive is still plugged in.
fn translate(
    completion: &Completion,
    present: impl FnOnce() -> bool,
) -> Result<usize, CommandError> {
    const CHECK_CONDITION: u8 = 0x02;
    // scsi_status.h: host bytes, and the driver byte older kernels use for timeouts.
    const DID_NO_CONNECT: u16 = 0x01;
    const DID_TIME_OUT: u16 = 0x03;
    const DID_BAD_TARGET: u16 = 0x04;
    const DRIVER_TIMEOUT: u16 = 0x06;

    if completion.is_good() {
        return Ok(completion.transferred);
    }
    let (status, host) = (completion.status, completion.host_status);
    let driver = completion.driver_status & 0x0F;
    if host == 0 && status == CHECK_CONDITION {
        return Err(SenseData::parse(&completion.sense).map_or_else(
            || CommandError::Transport("the drive gave no reason for an error".to_string()),
            CommandError::Sense,
        ));
    }
    Err(match host {
        DID_NO_CONNECT | DID_BAD_TARGET => CommandError::Gone,
        _ if !present() => CommandError::Gone,
        DID_TIME_OUT => CommandError::Timeout,
        _ if driver == DRIVER_TIMEOUT => CommandError::Timeout,
        _ => CommandError::Transport(format!(
            "SCSI status {status:#04x}, host {host:#04x}, driver {driver:#04x}"
        )),
    })
}

/// A drive we only ask questions, next to other programs. The kernel refuses commands that write.
struct SharedDrive {
    id: String,
    file: File,
}

impl DriveConnection for SharedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        send(&self.id, &self.file, cdb, data, timeout)
    }
}

/// A drive nobody else can use until this is dropped.
pub struct ClaimedDrive {
    id: String,
    /// `None` only while dropping.
    held: Option<(File, DriveSessionGuard)>,
    max_transfer_bytes: usize,
    tray_locked: bool,
    /// We pushed the disc out.
    ejected: bool,
}

impl ClaimedDrive {
    /// Stops playback from the drive and takes the drive over. Fails when something else is using
    /// it, or when its disc is mounted, which no blank disc is.
    pub fn claim(drive_id: &str) -> Result<Self, BurnError> {
        let id = device_path(drive_id)?;
        let session = reserve(&id)?;
        let file = open_exclusive(&id)?;
        Ok(Self {
            max_transfer_bytes: max_transfer_bytes(&id),
            id,
            held: Some((file, session)),
            tray_locked: false,
            ejected: false,
        })
    }

    /// Gives the drive back. Returns its id, or `None` if it has no disc anymore.
    pub fn release(mut self) -> Option<String> {
        self.give_back();
        (!self.ejected && is_present(&self.id)).then(|| self.id.clone())
    }

    fn give_back(&mut self) {
        // The writer unlocks the tray itself, unless it panicked.
        if self.tray_locked {
            let _ = self.execute(
                &prevent_removal(false),
                DataPhase::None,
                Duration::from_secs(10),
            );
        }
        let Some((file, session)) = self.held.take() else {
            return;
        };
        // In this order: whoever hears that the drive is free can open it.
        drop(file);
        drop(session);
        monitor::disc_rewritten(self.id.clone());
    }
}

impl Drop for ClaimedDrive {
    fn drop(&mut self) {
        self.give_back();
    }
}

impl DriveConnection for ClaimedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let (file, _) = self.held.as_ref().ok_or(CommandError::Gone)?;
        let result = send(&self.id, file, cdb, data, timeout);
        if result.is_ok() && cdb[0] == PREVENT_ALLOW_MEDIUM_REMOVAL {
            self.tray_locked = cdb[4] & 1 != 0;
        }
        self.ejected |= result.is_ok() && cdb == eject();
        result
    }

    fn max_transfer_bytes(&self) -> usize {
        self.max_transfer_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cd::platform::session;

    fn completion(status: u8, host_status: u16, driver_status: u16) -> Completion {
        Completion {
            status,
            host_status,
            driver_status,
            sense: [0; sg_io::SENSE_LEN],
            transferred: 12,
        }
    }

    #[test]
    fn a_good_command_returns_its_byte_count() {
        assert_eq!(translate(&completion(0, 0, 0), || true), Ok(12));
    }

    #[test]
    fn sense_data_comes_through_with_and_without_the_driver_byte() {
        for driver in [0, 8] {
            let mut failed = completion(2, 0, driver);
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
        }
    }

    #[test]
    fn an_error_without_sense_is_not_mistaken_for_success() {
        for failed in [
            completion(2, 0, 8),
            completion(8, 0, 0),
            completion(0, 7, 0),
        ] {
            assert!(matches!(
                translate(&failed, || true),
                Err(CommandError::Transport(_))
            ));
        }
    }

    #[test]
    fn timeouts_are_told_apart() {
        for late in [completion(0, 3, 0), completion(0, 0, 6)] {
            assert_eq!(translate(&late, || true), Err(CommandError::Timeout));
        }
    }

    #[test]
    fn an_unplugged_drive_is_gone_however_linux_says_so() {
        assert_eq!(
            translate(&completion(0, 1, 0), || true),
            Err(CommandError::Gone)
        );
        for host in [3, 5, 7] {
            let failed = completion(0, host, 0);
            assert_eq!(translate(&failed, || false), Err(CommandError::Gone));
        }
        let refused = |errno| io::Error::from_raw_os_error(errno);
        assert_eq!(
            translate_refusal(&refused(libc::ENXIO), || true),
            CommandError::Gone
        );
        assert_eq!(
            translate_refusal(&refused(libc::EIO), || false),
            CommandError::Gone
        );
        assert!(matches!(
            translate_refusal(&refused(libc::EPERM), || true),
            CommandError::Transport(_)
        ));
    }

    #[test]
    fn a_refused_claim_says_why() {
        use BurnErrorCode as C;
        for (errno, mounted, code) in [
            (libc::EBUSY, true, C::DiscNotBlank),
            (libc::EBUSY, false, C::DriveInUse),
            (libc::ENOENT, false, C::DriveGone),
            (libc::EROFS, false, C::DriveCantBurn),
            (libc::EACCES, false, C::DriveFault),
            (libc::EIO, false, C::DriveFault),
        ] {
            let failure = open_failure(&io::Error::from_raw_os_error(errno), mounted);
            assert_eq!(failure.code, code, "{errno}");
            assert!(!failure.disc_spoiled);
        }
    }

    #[test]
    fn mounts_are_matched_by_whole_device() {
        let mounts = "/dev/sr10 /run/media/a iso9660 ro 0 0\ntmpfs /dev/sr1 tmpfs rw 0 0\n";
        assert!(is_mounted(mounts, "/dev/sr10"));
        assert!(!is_mounted(mounts, "/dev/sr1"));
    }

    #[test]
    fn a_drive_that_isnt_there_is_not_claimed() {
        let id = "/dev/sr987";
        let error = ClaimedDrive::claim(id).err().unwrap();
        assert_eq!(error.code, BurnErrorCode::DriveGone);
        assert!(!session::is_burning(id), "the reservation is undone");
        session::remove_drive(id);
        assert!(ClaimedDrive::claim("/dev/sda").is_err());
    }
}
