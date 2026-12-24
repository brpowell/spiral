//! SCSI commands to an optical drive through Windows' `IOCTL_SCSI_PASS_THROUGH_DIRECT`.
#![cfg(target_os = "windows")]

use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::ffi::c_void;
use std::io;
use std::mem::{offset_of, size_of};
use std::ptr::NonNull;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, WIN32_ERROR};
use windows::Win32::Storage::IscsiDisc::{
    IOCTL_SCSI_PASS_THROUGH_DIRECT, SCSI_IOCTL_DATA_IN, SCSI_IOCTL_DATA_OUT,
    SCSI_IOCTL_DATA_UNSPECIFIED, SCSI_PASS_THROUGH_DIRECT,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::cd::burn::writer::connection::DataPhase;

pub const SENSE_LEN: usize = 32;
/// Memory page on every architecture Windows runs Spiral on.
pub const PAGE_BYTES: usize = 4096;

/// `SCSI_PASS_THROUGH_DIRECT` followed by its sense buffer, as the IOCTL expects.
#[repr(C)]
struct Request {
    sptd: SCSI_PASS_THROUGH_DIRECT,
    sense: [u8; SENSE_LEN],
}

/// How a command that reached the drive ended.
pub struct Completion {
    /// SCSI status from the drive.
    pub status: u8,
    pub sense: [u8; SENSE_LEN],
    /// As the adapter counted. Some USB bridges count wrong.
    pub transferred: usize,
}

/// Memory an adapter can transfer to and from directly. Starting on a page satisfies every
/// alignment Windows defines for adapters (512 bytes at most), and spans the fewest pages.
struct TransferBuffer {
    start: NonNull<u8>,
    layout: Layout,
}

impl TransferBuffer {
    /// Zeroed. `length` must not be 0.
    fn new(length: usize) -> io::Result<Self> {
        let layout = Layout::from_size_align(length, PAGE_BYTES)
            .ok()
            .filter(|layout| layout.size() > 0)
            .ok_or(io::ErrorKind::InvalidInput)?;
        // The size was just checked not to be 0.
        let start = NonNull::new(unsafe { alloc_zeroed(layout) })
            .unwrap_or_else(|| handle_alloc_error(layout));
        Ok(Self { start, layout })
    }

    fn bytes(&mut self) -> &mut [u8] {
        // Allocated and initialized with this length, and borrowed as long as `self` is.
        unsafe { std::slice::from_raw_parts_mut(self.start.as_ptr(), self.layout.size()) }
    }
}

impl Drop for TransferBuffer {
    fn drop(&mut self) {
        unsafe { dealloc(self.start.as_ptr(), self.layout) };
    }
}

/// Send one command and wait for it. An error means that Windows has no answer from the drive.
///
/// Never repeats a command. `handle` must have been opened for reading and writing.
pub fn send(
    handle: HANDLE,
    cdb: &[u8],
    data: DataPhase<'_>,
    timeout: Duration,
) -> io::Result<Completion> {
    let (direction, length) = match &data {
        DataPhase::In(buf) if !buf.is_empty() => (SCSI_IOCTL_DATA_IN, buf.len()),
        DataPhase::Out(buf) if !buf.is_empty() => (SCSI_IOCTL_DATA_OUT, buf.len()),
        _ => (SCSI_IOCTL_DATA_UNSPECIFIED, 0),
    };
    let mut buffer = match length {
        0 => None,
        length => Some(TransferBuffer::new(length)?),
    };
    if let (Some(buffer), DataPhase::Out(source)) = (&mut buffer, &data) {
        buffer.bytes().copy_from_slice(source);
    }
    let mut request = Request {
        sptd: SCSI_PASS_THROUGH_DIRECT {
            Length: size_of::<SCSI_PASS_THROUGH_DIRECT>() as u16,
            CdbLength: cdb.len() as u8,
            SenseInfoLength: SENSE_LEN as u8,
            DataIn: direction as u8,
            DataTransferLength: u32::try_from(length)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            TimeOutValue: whole_seconds(timeout),
            DataBuffer: buffer
                .as_ref()
                .map_or(std::ptr::null_mut(), |buffer| buffer.start.as_ptr().cast()),
            SenseInfoOffset: offset_of!(Request, sense) as u32,
            ..Default::default()
        },
        sense: [0; SENSE_LEN],
    };
    request
        .sptd
        .Cdb
        .get_mut(..cdb.len())
        .ok_or(io::ErrorKind::InvalidInput)?
        .copy_from_slice(cdb);

    let pointer: *mut Request = &mut request;
    // Windows reads and answers in the same block. The block and the buffer it points to outlive
    // the call, which returns once the command is over.
    unsafe {
        device_io_control(
            handle,
            IOCTL_SCSI_PASS_THROUGH_DIRECT,
            (pointer.cast(), size_of::<Request>()),
            (pointer.cast(), size_of::<Request>()),
        )?;
    }
    // All of it, whatever the count says: the rest is zeros.
    if let (Some(buffer), DataPhase::In(target)) = (&mut buffer, data) {
        target.copy_from_slice(buffer.bytes());
    }
    Ok(Completion {
        status: request.sptd.ScsiStatus,
        sense: request.sense,
        transferred: (request.sptd.DataTransferLength as usize).min(length),
    })
}

/// Windows takes the timeout in seconds. Never less than was asked for, and never 0.
fn whole_seconds(timeout: Duration) -> u32 {
    let round_up = u64::from(timeout.subsec_nanos() > 0);
    u32::try_from(timeout.as_secs().saturating_add(round_up))
        .unwrap_or(u32::MAX)
        .max(1)
}

/// Send a control code with an input and an output of fixed size, either of which may be missing.
///
/// `I` and `O` must be what the control code takes and gives, and `O` valid for any bytes.
pub unsafe fn control<I, O>(
    handle: HANDLE,
    code: u32,
    input: Option<&I>,
    output: Option<&mut O>,
) -> io::Result<()> {
    let input = input.map_or((std::ptr::null(), 0), |input| {
        (std::ptr::from_ref(input).cast(), size_of::<I>())
    });
    let output = output.map_or((std::ptr::null_mut(), 0), |output| {
        (std::ptr::from_mut(output).cast(), size_of::<O>())
    });
    device_io_control(handle, code, input, output)
}

unsafe fn device_io_control(
    handle: HANDLE,
    code: u32,
    (input, input_len): (*const c_void, usize),
    (output, output_len): (*mut c_void, usize),
) -> io::Result<()> {
    let mut returned = 0u32;
    DeviceIoControl(
        handle,
        code,
        (!input.is_null()).then_some(input),
        input_len as u32,
        (!output.is_null()).then_some(output),
        output_len as u32,
        Some(&mut returned),
        None,
    )
    .map_err(|err| os_error(&err))
}

/// Keeps the Win32 error code, which `io::Error::from` would wrap in an HRESULT.
pub fn os_error(error: &windows::core::Error) -> io::Error {
    match WIN32_ERROR::from_error(error) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn the_request_is_laid_out_as_windows_expects() {
        assert_eq!(size_of::<SCSI_PASS_THROUGH_DIRECT>(), 56);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, DataTransferLength), 12);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, DataBuffer), 24);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, SenseInfoOffset), 32);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, Cdb), 36);
        assert_eq!(offset_of!(Request, sense), 56);
        assert_eq!(size_of::<Request>(), 88);
    }

    #[test]
    fn transfer_buffers_start_on_a_page() {
        for length in [1, 34, 2352, 27 * 2352, 64 * 1024] {
            let mut buffer = TransferBuffer::new(length).unwrap();
            assert_eq!(buffer.start.as_ptr() as usize % PAGE_BYTES, 0);
            assert_eq!(buffer.bytes(), vec![0; length]);
        }
        assert!(TransferBuffer::new(0).is_err());
    }

    #[test]
    fn timeouts_are_never_cut_short() {
        for (timeout, seconds) in [
            (Duration::ZERO, 1),
            (Duration::from_millis(1), 1),
            (Duration::from_millis(1500), 2),
            (Duration::from_secs(240), 240),
            (Duration::MAX, u32::MAX),
        ] {
            assert_eq!(whole_seconds(timeout), seconds, "{timeout:?}");
        }
    }

    #[test]
    fn a_file_that_is_no_drive_refuses_commands() {
        let file = tempfile::tempfile().unwrap();
        let handle = HANDLE(file.as_raw_handle());
        let second = Duration::from_secs(1);
        let mut answer = [0xAA; 36];
        for data in [
            DataPhase::None,
            DataPhase::In(&mut answer),
            DataPhase::Out(&[1; 7]),
        ] {
            let error = send(handle, &[0; 6], data, second).err().unwrap();
            // A plain Win32 code, not an HRESULT.
            assert!(matches!(error.raw_os_error(), Some(1..=0xFFFF)), "{error}");
        }
        assert_eq!(answer, [0xAA; 36]);
        let too_long = send(handle, &[0; 17], DataPhase::None, second);
        assert_eq!(
            too_long.err().map(|err| err.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
    }
}
