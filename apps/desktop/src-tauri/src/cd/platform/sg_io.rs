//! SCSI commands to an optical drive through Linux's `SG_IO` ioctl.
#![cfg(target_os = "linux")]

use std::io;
use std::os::fd::RawFd;
use std::time::Duration;

use crate::cd::burn::writer::connection::DataPhase;

// scsi/sg.h
const SG_IO: libc::c_ulong = 0x2285;
const SG_DXFER_NONE: i32 = -1;
const SG_DXFER_TO_DEV: i32 = -2;
const SG_DXFER_FROM_DEV: i32 = -3;

pub const SENSE_LEN: usize = 64;

#[repr(C)]
struct SgIoHdr {
    interface_id: i32,
    dxfer_direction: i32,
    cmd_len: u8,
    mx_sb_len: u8,
    iovec_count: u16,
    dxfer_len: u32,
    dxferp: *mut libc::c_void,
    cmdp: *mut u8,
    sbp: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    usr_ptr: *mut libc::c_void,
    status: u8,
    masked_status: u8,
    msg_status: u8,
    sb_len_wr: u8,
    host_status: u16,
    driver_status: u16,
    resid: i32,
    duration: u32,
    info: u32,
}

/// How a command that was handed to the kernel ended.
pub struct Completion {
    /// SCSI status from the drive.
    pub status: u8,
    /// `DID_*`: what the host adapter ran into, 0 for nothing.
    pub host_status: u16,
    /// `DRIVER_*`: what the kernel's SCSI layer has to add.
    pub driver_status: u16,
    pub sense: [u8; SENSE_LEN],
    pub transferred: usize,
}

impl Completion {
    pub fn is_good(&self) -> bool {
        self.status == 0 && self.host_status == 0 && self.driver_status == 0
    }
}

/// Send one command and wait for it. An error means that the kernel didn't take it.
///
/// The kernel never repeats these commands. It refuses the ones that write unless `fd` was opened
/// for writing.
pub fn send(
    fd: RawFd,
    cdb: &[u8],
    data: DataPhase<'_>,
    timeout: Duration,
) -> io::Result<Completion> {
    let (direction, pointer, length) = match data {
        DataPhase::None => (SG_DXFER_NONE, std::ptr::null_mut(), 0),
        DataPhase::In(buf) => (SG_DXFER_FROM_DEV, buf.as_mut_ptr(), buf.len()),
        // The kernel only reads from it.
        DataPhase::Out(buf) => (SG_DXFER_TO_DEV, buf.as_ptr().cast_mut(), buf.len()),
    };
    let invalid = |_| io::Error::from(io::ErrorKind::InvalidInput);
    let mut cdb = cdb.to_vec();
    let mut sense = [0u8; SENSE_LEN];
    let mut hdr = SgIoHdr {
        interface_id: i32::from(b'S'),
        dxfer_direction: direction,
        cmd_len: u8::try_from(cdb.len()).map_err(invalid)?,
        mx_sb_len: SENSE_LEN as u8,
        iovec_count: 0,
        dxfer_len: u32::try_from(length).map_err(invalid)?,
        dxferp: pointer.cast(),
        cmdp: cdb.as_mut_ptr(),
        sbp: sense.as_mut_ptr(),
        // 0 would mean the kernel's default.
        timeout: u32::try_from(timeout.as_millis())
            .unwrap_or(u32::MAX)
            .max(1),
        flags: 0,
        pack_id: 0,
        usr_ptr: std::ptr::null_mut(),
        status: 0,
        masked_status: 0,
        msg_status: 0,
        sb_len_wr: 0,
        host_status: 0,
        driver_status: 0,
        resid: 0,
        duration: 0,
        info: 0,
    };
    // Every pointer in the header outlives the call, which returns once the command is over.
    if unsafe { libc::ioctl(fd, SG_IO, &mut hdr) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Completion {
        status: hdr.status,
        host_status: hdr.host_status,
        driver_status: hdr.driver_status,
        sense,
        transferred: length.saturating_sub(hdr.resid.max(0) as usize),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn header_size_matches_the_kernel() {
        assert_eq!(std::mem::size_of::<SgIoHdr>(), 88);
    }

    #[test]
    fn a_file_that_is_no_drive_refuses_commands() {
        use std::os::fd::AsRawFd;
        let file = std::fs::File::open("/dev/null").unwrap();
        let sent = send(
            file.as_raw_fd(),
            &[0; 6],
            DataPhase::None,
            Duration::from_secs(1),
        );
        assert!(sent.is_err());
    }
}
