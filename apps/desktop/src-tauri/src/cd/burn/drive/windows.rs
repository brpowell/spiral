//! Windows drives, through SCSI pass-through.
//!
//! A claim holds two handles:
//!
//! - The drive itself, opened by its device interface, with `cdrom.sys`'s exclusive access.
//!   Meanwhile Windows refuses everybody else's commands and stops looking for new discs. This is
//!   what protects the burn, so there is no claim without it. It can't be had through `\\.\D:`:
//!   that handle belongs to the file system, and `cdrom.sys` only knows handles it opened itself.
//! - The volume, `\\.\D:`, locked and dismounted, so that no file system keeps what it knew of the
//!   disc. Even a blank disc has a volume that programs can hold open. If one does, the burn goes
//!   on without this lock: exclusive access keeps that program off the drive all the same.
//!
//! Windows takes both back when the handles are closed, which it does itself if Spiral dies. It
//! then announces the disc as if it was just put in, so everybody looks at it again. The drive
//! keeps its letter throughout.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Devices::Cdrom::{
    ExclusiveAccessLockDevice, CDROM_EXCLUSIVE_ACCESS, CDROM_EXCLUSIVE_LOCK,
    CDROM_LOCK_IGNORE_VOLUME, IOCTL_CDROM_EXCLUSIVE_ACCESS,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_UNIT, ERROR_BUSY, ERROR_DEVICE_NOT_CONNECTED,
    ERROR_DEVICE_REMOVED, ERROR_DEV_NOT_EXIST, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
    ERROR_NOT_READY, ERROR_NO_MEDIA_IN_DRIVE, ERROR_NO_SUCH_DEVICE, ERROR_PATH_NOT_FOUND,
    ERROR_SEM_TIMEOUT, ERROR_SHARING_VIOLATION, ERROR_TIMEOUT, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows::Win32::System::Ioctl::{
    PropertyStandardQuery, StorageAdapterProperty, FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME,
    GUID_DEVINTERFACE_CDROM, IOCTL_STORAGE_EJECTION_CONTROL, IOCTL_STORAGE_GET_DEVICE_NUMBER,
    IOCTL_STORAGE_QUERY_PROPERTY, PREVENT_MEDIA_REMOVAL, STORAGE_DEVICE_NUMBER,
    STORAGE_PROPERTY_QUERY,
};

use super::common::{failure, reserve, IDLE_WAIT};
use crate::activity_log::{self, LogLevel};
use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::check_drive;
use crate::cd::burn::writer::commands::{eject, PREVENT_ALLOW_MEDIUM_REMOVAL};
use crate::cd::burn::writer::connection::{CommandError, DataPhase, DriveConnection, SenseData};
use crate::cd::burn::writer::error::{BurnError, BurnErrorCode};
use crate::cd::monitor;
use crate::cd::platform::session::DriveSessionGuard;
use crate::cd::platform::sptd::{self, Completion, PAGE_BYTES};
use crate::cd::platform::windows::{is_optical_disc_volume, normalize_drive_id};

/// USB bridges are only sure to take this much at once.
const MAX_TRANSFER_BYTES: usize = 64 * 1024;
/// How Windows' event log and other burning programs name who has the drive. It allows letters,
/// digits, spaces and `.,:;-_`, and needs a zero at the end.
const CALLER_NAME: &[u8] = b"Spiral";

/// Ask what the drive and its disc can do. Others can keep using the drive.
pub fn query_drive(drive_id: &str) -> Result<DriveReport, BurnError> {
    let id = drive_letter(drive_id)?;
    let device = open_device(&id).map_err(|err| claim_failure(&err))?;
    check_drive(&mut SharedDrive { id, device })
}

fn drive_letter(drive_id: &str) -> Result<String, BurnError> {
    normalize_drive_id(drive_id)
        .filter(|id| is_present(id))
        .ok_or_else(|| failure(BurnErrorCode::DriveGone, "There is no such drive."))
}

/// Whether the letter still belongs to an optical drive. Doesn't bother the drive.
fn is_present(id: &str) -> bool {
    is_optical_disc_volume(id)
}

fn open(path: &str, options: &mut OpenOptions) -> io::Result<File> {
    options
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .open(path)
}

/// Opens the drive itself for commands, past any file system.
fn open_device(id: &str) -> io::Result<File> {
    // Without asking for any access, neither open reaches the disc.
    let number_of = |path: &str| device_number(&open(path, OpenOptions::new().access_mode(0))?);
    let wanted = number_of(&format!(r"\\.\{id}"))?;
    let path = interface_paths()?
        .into_iter()
        .find(|path| number_of(path).is_ok_and(|number| number == wanted))
        .ok_or_else(|| os_error(ERROR_FILE_NOT_FOUND))?;
    open(&path, OpenOptions::new().read(true).write(true))
}

/// The device type and number, which are the same however a drive was opened.
fn device_number(device: &File) -> io::Result<(u32, u32)> {
    let mut number = STORAGE_DEVICE_NUMBER::default();
    control::<(), _>(
        device,
        IOCTL_STORAGE_GET_DEVICE_NUMBER,
        None,
        Some(&mut number),
    )?;
    Ok((number.DeviceType, number.DeviceNumber))
}

/// Device paths of all optical drives that are plugged in.
fn interface_paths() -> io::Result<Vec<String>> {
    let failed = |result| io::Error::other(format!("can't list optical drives ({result:?})"));
    let (class, all) = (&GUID_DEVINTERFACE_CDROM, PCWSTR::null());
    let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let mut length = 0;
    let result = unsafe { CM_Get_Device_Interface_List_SizeW(&mut length, class, all, present) };
    if result != CR_SUCCESS {
        return Err(failed(result));
    }
    let mut list = vec![0u16; length as usize];
    let result = unsafe { CM_Get_Device_Interface_ListW(class, all, &mut list, present) };
    if result != CR_SUCCESS {
        return Err(failed(result));
    }
    Ok(split_list(&list))
}

/// Windows ends every entry with a zero, and the list with another one.
fn split_list(list: &[u16]) -> Vec<String> {
    list.split(|&unit| unit == 0)
        .filter(|entry| !entry.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn control<I, O>(
    file: &File,
    code: u32,
    input: Option<&I>,
    output: Option<&mut O>,
) -> io::Result<()> {
    // Every caller in this file passes the structures that Windows documents for its code. The
    // outputs hold nothing but integers.
    unsafe { sptd::control(handle(file), code, input, output) }
}

fn os_error(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code.0 as i32)
}

fn win32_code(error: &io::Error) -> Option<WIN32_ERROR> {
    error.raw_os_error().map(|code| WIN32_ERROR(code as u32))
}

/// Repeats what fails because somebody has the drive, or because it isn't ready. Windows looks at
/// a disc for a moment whenever one goes in or changes, which is worth waiting for.
fn patiently<T>(start: Instant, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match attempt() {
            Err(err) if is_passing(&err) && start.elapsed() < IDLE_WAIT => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

fn is_passing(error: &io::Error) -> bool {
    win32_code(error).is_some_and(|code| is_taken(code) || code == ERROR_NOT_READY)
}

fn is_taken(code: WIN32_ERROR) -> bool {
    matches!(
        code,
        ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_BUSY
    )
}

fn is_unplugged(code: WIN32_ERROR) -> bool {
    matches!(
        code,
        ERROR_FILE_NOT_FOUND
            | ERROR_PATH_NOT_FOUND
            | ERROR_BAD_UNIT
            | ERROR_DEV_NOT_EXIST
            | ERROR_NO_SUCH_DEVICE
            | ERROR_DEVICE_NOT_CONNECTED
            | ERROR_DEVICE_REMOVED
    )
}

/// Locks the volume and takes the file system off it, until the file is closed.
fn lock_volume(id: &str, start: Instant) -> io::Result<File> {
    let volume = patiently(start, || {
        let volume = open(
            &format!(r"\\.\{id}"),
            OpenOptions::new().read(true).write(true),
        )?;
        control::<(), ()>(&volume, FSCTL_LOCK_VOLUME, None, None)?;
        Ok(volume)
    })?;
    // Only ever with the lock: otherwise it would pull the disc from under another program.
    if let Err(err) = control::<(), ()>(&volume, FSCTL_DISMOUNT_VOLUME, None, None) {
        log(&format!("Windows didn't dismount {id}: {err}"));
    }
    Ok(volume)
}

/// Has Windows refuse everybody else's commands to the drive, until `device` is closed.
fn lock_device(device: &File) -> io::Result<()> {
    let mut lock = CDROM_EXCLUSIVE_LOCK {
        Access: CDROM_EXCLUSIVE_ACCESS {
            RequestType: ExclusiveAccessLockDevice,
            // The volume counts as mounted until its last handle is closed, even dismounted.
            Flags: CDROM_LOCK_IGNORE_VOLUME,
        },
        ..Default::default()
    };
    lock.CallerName[..CALLER_NAME.len()].copy_from_slice(CALLER_NAME);
    control::<_, ()>(device, IOCTL_CDROM_EXCLUSIVE_ACCESS, Some(&lock), None)
}

/// Why Windows wouldn't give us the drive.
fn claim_failure(error: &io::Error) -> BurnError {
    use BurnErrorCode as C;
    match win32_code(error) {
        // Also what an account without the right to burn is told.
        Some(code) if is_taken(code) => failure(
            C::DriveInUse,
            &format!("Another app is using the drive. Quit it and try again. ({error})"),
        ),
        Some(code) if is_unplugged(code) => failure(C::DriveGone, "The drive was disconnected."),
        Some(ERROR_NOT_READY | ERROR_NO_MEDIA_IN_DRIVE) => {
            failure(C::NoDisc, "There is no disc in the drive.")
        }
        _ => failure(
            C::DriveFault,
            &format!("Windows couldn't open the drive ({error})."),
        ),
    }
}

/// The most one command can carry.
fn max_transfer_bytes(device: &File) -> usize {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageAdapterProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    // `STORAGE_ADAPTER_DESCRIPTOR`, of which only these integers matter: version, size, maximum
    // transfer length, maximum physical pages.
    let mut adapter = [0u32; 8];
    match control(
        device,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&query),
        Some(&mut adapter),
    ) {
        Ok(()) => transfer_limit(adapter[2], adapter[3]),
        Err(err) => {
            log(&format!(
                "Windows didn't say how much fits a command: {err}"
            ));
            MAX_TRANSFER_BYTES
        }
    }
}

/// What an adapter with these limits can take at once. 0 stands for a limit it didn't state.
fn transfer_limit(adapter_bytes: u32, adapter_pages: u32) -> usize {
    let stated = |limit: u32| (limit > 0).then_some(limit as usize);
    let bytes = stated(adapter_bytes).unwrap_or(usize::MAX);
    // One page less, as Windows' own drivers do it for buffers that start within a page.
    let pages = stated(adapter_pages).map_or(usize::MAX, |pages| {
        (pages - 1).max(1).saturating_mul(PAGE_BYTES)
    });
    MAX_TRANSFER_BYTES.min(bytes).min(pages)
}

fn send(
    id: &str,
    device: &File,
    cdb: &[u8],
    data: DataPhase<'_>,
    timeout: Duration,
) -> Result<usize, CommandError> {
    match sptd::send(handle(device), cdb, data, timeout) {
        Ok(completion) => translate(&completion),
        Err(err) => Err(translate_refusal(&err, || is_present(id))),
    }
}

/// Why there is no answer from the drive. `present` tells whether it is still plugged in.
fn translate_refusal(error: &io::Error, present: impl FnOnce() -> bool) -> CommandError {
    match win32_code(error) {
        Some(code) if is_unplugged(code) => CommandError::Gone,
        _ if !present() => CommandError::Gone,
        Some(ERROR_SEM_TIMEOUT | ERROR_TIMEOUT) => CommandError::Timeout,
        _ => CommandError::Transport(format!("pass-through: {error}")),
    }
}

/// What the drive's answer means.
///
/// A command that worked counts as whole even if fewer bytes were counted. The drive knows what it
/// took, while the count comes from the adapter, and some USB bridges get it wrong.
fn translate(completion: &Completion) -> Result<usize, CommandError> {
    const GOOD: u8 = 0x00;
    const CHECK_CONDITION: u8 = 0x02;
    match completion.status {
        GOOD => Ok(completion.transferred),
        CHECK_CONDITION => Err(SenseData::parse(&completion.sense).map_or_else(
            || CommandError::Transport("the drive gave no reason for an error".to_string()),
            CommandError::Sense,
        )),
        status => Err(CommandError::Transport(format!(
            "SCSI status {status:#04x}"
        ))),
    }
}

fn log(message: &str) {
    activity_log::log(LogLevel::Warn, "cd", message, None);
}

/// A drive we only ask questions, next to other programs.
struct SharedDrive {
    id: String,
    device: File,
}

impl DriveConnection for SharedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        send(&self.id, &self.device, cdb, data, timeout)
    }
}

struct Held {
    device: File,
    /// `None` if another program has the volume open.
    volume: Option<File>,
    session: DriveSessionGuard,
}

/// A drive nobody else can use until this is dropped.
pub struct ClaimedDrive {
    id: String,
    /// `None` only while dropping.
    held: Option<Held>,
    max_transfer_bytes: usize,
    /// We pushed the disc out.
    ejected: bool,
}

impl ClaimedDrive {
    /// Stops playback from the drive and takes the drive over. Fails when another program has
    /// exclusive access to it.
    pub fn claim(drive_id: &str) -> Result<Self, BurnError> {
        let id = drive_letter(drive_id)?;
        let session = reserve(&id)?;
        let refused = |err: io::Error| claim_failure(&err);
        let start = Instant::now();
        let device = patiently(start, || open_device(&id)).map_err(refused)?;
        let volume = lock_volume(&id, start)
            .map_err(|err| log(&format!("Burning without a lock on volume {id}: {err}")))
            .ok();
        // Waits anew: the volume may have used up the time.
        patiently(Instant::now(), || lock_device(&device)).map_err(refused)?;
        Ok(Self {
            max_transfer_bytes: max_transfer_bytes(&device),
            id,
            held: Some(Held {
                device,
                volume,
                session,
            }),
            ejected: false,
        })
    }

    /// Gives the drive back. Returns its id, or `None` if it has no disc anymore.
    pub fn release(mut self) -> Option<String> {
        self.give_back();
        (!self.ejected && is_present(&self.id)).then(|| self.id.clone())
    }

    fn give_back(&mut self) {
        let Some(held) = self.held.take() else {
            return;
        };
        // In this order: when Windows announces the disc, which it does on closing the device,
        // the volume can be mounted, and whoever hears that the drive is free can open it.
        drop(held.volume);
        drop(held.device);
        drop(held.session);
        monitor::disc_rewritten(self.id.clone());
    }
}

impl Drop for ClaimedDrive {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// Keeps the tray shut, or lets it open again. Unlike the drive's own command for it, this ends
/// with the handle, even if Spiral dies.
fn hold_tray(device: &File, shut: bool) -> io::Result<()> {
    let request = PREVENT_MEDIA_REMOVAL {
        PreventMediaRemoval: shut,
    };
    control::<_, ()>(device, IOCTL_STORAGE_EJECTION_CONTROL, Some(&request), None)
}

impl DriveConnection for ClaimedDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let device = &self.held.as_ref().ok_or(CommandError::Gone)?.device;
        if cdb[0] == PREVENT_ALLOW_MEDIUM_REMOVAL {
            return hold_tray(device, cdb[4] & 1 != 0)
                .map(|()| 0)
                .map_err(|err| translate_refusal(&err, || is_present(&self.id)));
        }
        let result = send(&self.id, device, cdb, data, timeout);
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
    use std::mem::{offset_of, size_of};
    use windows::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_INVALID_FUNCTION, ERROR_IO_DEVICE};
    use windows::Win32::System::Ioctl::STORAGE_ADAPTER_DESCRIPTOR;

    fn completion(status: u8, sense: &[u8]) -> Completion {
        let mut completion = Completion {
            status,
            sense: [0; sptd::SENSE_LEN],
            transferred: 12,
        };
        completion.sense[..sense.len()].copy_from_slice(sense);
        completion
    }

    #[test]
    fn a_good_command_returns_its_byte_count() {
        assert_eq!(translate(&completion(0, &[])), Ok(12));
    }

    #[test]
    fn sense_data_comes_through_deferred_or_not() {
        for (response, deferred) in [(0x70, false), (0xF1, true)] {
            let sense = [response, 0, 0x03, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0x0C, 0x09];
            let expected = SenseData {
                key: 3,
                asc: 0x0C,
                ascq: 0x09,
                deferred,
            };
            assert_eq!(
                translate(&completion(2, &sense)),
                Err(CommandError::Sense(expected))
            );
        }
    }

    #[test]
    fn an_error_without_sense_is_not_mistaken_for_success() {
        for status in [0x02, 0x08, 0x18, 0xFF] {
            assert!(matches!(
                translate(&completion(status, &[])),
                Err(CommandError::Transport(_))
            ));
        }
    }

    #[test]
    fn a_command_without_an_answer_says_why() {
        let refused = |code, present| translate_refusal(&os_error(code), || present);
        assert_eq!(refused(ERROR_SEM_TIMEOUT, true), CommandError::Timeout);
        assert_eq!(
            refused(ERROR_DEVICE_NOT_CONNECTED, true),
            CommandError::Gone
        );
        for code in [ERROR_GEN_FAILURE, ERROR_IO_DEVICE, ERROR_SEM_TIMEOUT] {
            assert_eq!(refused(code, false), CommandError::Gone);
        }
        for code in [ERROR_IO_DEVICE, ERROR_ACCESS_DENIED] {
            assert!(matches!(refused(code, true), CommandError::Transport(_)));
        }
    }

    #[test]
    fn a_refused_claim_says_why() {
        use BurnErrorCode as C;
        for (code, expected) in [
            (ERROR_ACCESS_DENIED, C::DriveInUse),
            (ERROR_SHARING_VIOLATION, C::DriveInUse),
            (ERROR_FILE_NOT_FOUND, C::DriveGone),
            (ERROR_DEVICE_NOT_CONNECTED, C::DriveGone),
            (ERROR_NOT_READY, C::NoDisc),
            (ERROR_NO_MEDIA_IN_DRIVE, C::NoDisc),
            (ERROR_INVALID_FUNCTION, C::DriveFault),
        ] {
            let failure = claim_failure(&os_error(code));
            assert_eq!(failure.code, expected, "{code:?}");
            assert!(!failure.disc_spoiled);
        }
        let failure = claim_failure(&io::Error::other("no list"));
        assert_eq!(failure.code, C::DriveFault);
    }

    #[test]
    fn only_what_may_pass_is_waited_for() {
        let mut attempts = 0;
        let result = patiently(Instant::now(), || {
            attempts += 1;
            match attempts {
                1 => Err(os_error(ERROR_ACCESS_DENIED)),
                2 => Err(os_error(ERROR_NOT_READY)),
                _ => Ok(attempts),
            }
        });
        assert_eq!(result.unwrap(), 3);

        let mut attempts = 0;
        let mut refuse = |code| {
            attempts += 1;
            Err::<(), _>(os_error(code))
        };
        assert!(patiently(Instant::now(), || refuse(ERROR_INVALID_FUNCTION)).is_err());
        let long_ago = Instant::now() - IDLE_WAIT;
        assert!(patiently(long_ago, || refuse(ERROR_ACCESS_DENIED)).is_err());
        assert_eq!(attempts, 2);
    }

    #[test]
    fn transfers_stay_within_every_limit() {
        const KIB: u32 = 1024;
        for (bytes, pages, limit) in [
            (0, 0, 64 * KIB),
            (1024 * KIB, 256, 64 * KIB),
            (64 * KIB, 17, 64 * KIB),
            (32 * KIB, 17, 32 * KIB),
            (128 * KIB, 9, 32 * KIB),
            (u32::MAX, u32::MAX, 64 * KIB),
            (64 * KIB, 1, 4 * KIB),
        ] {
            assert_eq!(
                transfer_limit(bytes, pages),
                limit as usize,
                "{bytes} {pages}"
            );
        }
    }

    #[test]
    fn structures_are_laid_out_as_windows_expects() {
        assert_eq!(size_of::<CDROM_EXCLUSIVE_LOCK>(), 72);
        assert_eq!(offset_of!(CDROM_EXCLUSIVE_LOCK, CallerName), 8);
        assert_eq!(size_of::<PREVENT_MEDIA_REMOVAL>(), 1);
        assert_eq!(size_of::<STORAGE_DEVICE_NUMBER>(), 12);
        assert_eq!(
            size_of::<STORAGE_ADAPTER_DESCRIPTOR>(),
            size_of::<[u32; 8]>()
        );
        let words = |offset: usize| offset / size_of::<u32>();
        let bytes = offset_of!(STORAGE_ADAPTER_DESCRIPTOR, MaximumTransferLength);
        let pages = offset_of!(STORAGE_ADAPTER_DESCRIPTOR, MaximumPhysicalPages);
        assert_eq!((words(bytes), words(pages)), (2, 3));
    }

    #[test]
    fn the_caller_name_is_one_windows_accepts() {
        let max = size_of::<CDROM_EXCLUSIVE_LOCK>() - size_of::<CDROM_EXCLUSIVE_ACCESS>();
        assert!((1..max).contains(&CALLER_NAME.len()));
        assert!(CALLER_NAME
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b" .,:;-_".contains(byte)));
    }

    #[test]
    fn device_lists_are_split_at_the_zeros() {
        let list = |text: &str| split_list(&text.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            list("\\\\?\\usb#cdrom\0\\\\?\\ide#cdrom\0\0"),
            [r"\\?\usb#cdrom", r"\\?\ide#cdrom"]
        );
        assert!(list("\0").is_empty());
        assert!(list("").is_empty());
    }

    #[test]
    fn listing_the_drives_works_without_any() {
        for path in interface_paths().unwrap() {
            assert!(path.starts_with(r"\\?\"), "{path}");
        }
    }

    #[test]
    fn a_disk_or_a_missing_drive_is_not_claimed() {
        let missing = ('E'..='Z')
            .map(|letter| format!("{letter}:"))
            .find(|id| !is_present(id))
            .unwrap();
        for id in ["C:", &missing, ""] {
            let error = ClaimedDrive::claim(id).err().unwrap();
            assert_eq!(error.code, BurnErrorCode::DriveGone, "{id:?}");
            assert!(!session::is_burning(id));
            assert!(query_drive(id).is_err());
        }
    }
}
