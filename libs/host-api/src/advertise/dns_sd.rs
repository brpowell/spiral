//! macOS: registers with the system's mDNS responder (mDNSResponder) through
//! `dns_sd.h`, which libSystem exports, so nothing extra is linked.
//!
//! One shared connection to the responder carries a registration per
//! interface. A thread waits on the connection's socket and hands replies
//! to `DNSServiceProcessResult`, which logs renames and errors; the only
//! data it reads comes from the local responder, never the LAN.
//! Deallocating a registration has the responder send its goodbye.

use super::bonjour::{AdvertiseError, Service};
use super::txt_record_data;
use spiral_sync::discovery::SERVICE_TYPE;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::thread::JoinHandle;
use std::time::Duration;

#[repr(C)]
struct DnsServiceOpaque {
    _private: [u8; 0],
}

type DnsServiceRef = *mut DnsServiceOpaque;
type DnsServiceFlags = u32;
type DnsServiceErrorType = i32;
type DnsServiceRegisterReply = Option<
    unsafe extern "C" fn(
        DnsServiceRef,
        DnsServiceFlags,
        DnsServiceErrorType,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
    ),
>;

const K_DNS_SERVICE_FLAGS_ADD: DnsServiceFlags = 0x2;
const K_DNS_SERVICE_FLAGS_SHARE_CONNECTION: DnsServiceFlags = 0x4000;
const K_DNS_SERVICE_ERR_NO_ERROR: DnsServiceErrorType = 0;

extern "C" {
    fn DNSServiceCreateConnection(sd_ref: *mut DnsServiceRef) -> DnsServiceErrorType;
    #[allow(clippy::too_many_arguments)]
    fn DNSServiceRegister(
        sd_ref: *mut DnsServiceRef,
        flags: DnsServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt_record: *const c_void,
        callback: DnsServiceRegisterReply,
        context: *mut c_void,
    ) -> DnsServiceErrorType;
    fn DNSServiceRefSockFD(sd_ref: DnsServiceRef) -> c_int;
    fn DNSServiceProcessResult(sd_ref: DnsServiceRef) -> DnsServiceErrorType;
    fn DNSServiceRefDeallocate(sd_ref: DnsServiceRef);
}

/// A `DNSServiceRef`. The API isn't thread-safe: the reply thread uses the
/// connection only until it is joined, and only then is anything freed.
struct Ref(DnsServiceRef);

// SAFETY: see `Ref`; no two threads use a ref at once.
unsafe impl Send for Ref {}

pub(super) struct Registration {
    connection: Ref,
    services: Vec<Ref>,
    /// Writing to it wakes the reply thread to exit.
    wake: OwnedFd,
    replies: Option<JoinHandle<()>>,
}

impl Registration {
    pub fn start(service: &Service) -> Result<Self, AdvertiseError> {
        let name = c_string(&service.instance)?;
        let regtype = c_string(SERVICE_TYPE)?;
        let txt = txt_record_data(&service.spki_sha256);
        let txt_len = u16::try_from(txt.len())
            .map_err(|_| AdvertiseError::Responder("TXT record too long".into()))?;

        let mut connection: DnsServiceRef = ptr::null_mut();
        // SAFETY: an out pointer to a local.
        check(unsafe { DNSServiceCreateConnection(&mut connection) })?;
        let connection = Ref(connection);
        let mut services = Vec::with_capacity(service.interfaces.len());
        for interface in &service.interfaces {
            // With ShareConnection, the ref passed in is the connection and
            // the ref written back is this registration's.
            let mut registration = connection.0;
            // SAFETY: the strings and TXT data outlive the call, which copies
            // them; a null domain and host mean the defaults (`local.` and
            // this computer's own host name).
            let result = unsafe {
                DNSServiceRegister(
                    &mut registration,
                    K_DNS_SERVICE_FLAGS_SHARE_CONNECTION,
                    interface.index,
                    name.as_ptr(),
                    regtype.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    service.port.to_be(),
                    txt_len,
                    txt.as_ptr().cast(),
                    Some(on_register),
                    ptr::null_mut(),
                )
            };
            if let Err(e) = check(result) {
                release(services, connection);
                return Err(e);
            }
            services.push(Ref(registration));
        }

        let (wake_read, wake) = match pipe() {
            Ok(pipe) => pipe,
            Err(e) => {
                release(services, connection);
                return Err(AdvertiseError::Responder(format!("pipe: {e}")));
            }
        };
        // SAFETY: a live connection.
        let socket = unsafe { DNSServiceRefSockFD(connection.0) };
        let reader = Ref(connection.0);
        let replies = std::thread::Builder::new()
            .name("spiral-dns-sd".into())
            .spawn(move || process_replies(reader, socket, wake_read));
        let replies = match replies {
            Ok(replies) => replies,
            Err(e) => {
                release(services, connection);
                return Err(AdvertiseError::Responder(format!("reply thread: {e}")));
            }
        };
        Ok(Registration {
            connection,
            services,
            wake,
            replies: Some(replies),
        })
    }

    /// Deregisters at once: the responder sends the goodbyes. The reply
    /// thread exits within a moment of being woken.
    pub fn stop(mut self, _bound: Duration) {
        self.release();
    }

    pub fn stop_detached(mut self) {
        self.release();
    }

    fn release(&mut self) {
        // SAFETY: writes one byte from a local buffer to our own pipe.
        unsafe { libc::write(self.wake.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        if let Some(replies) = self.replies.take() {
            let _ = replies.join();
        }
        let services = std::mem::take(&mut self.services);
        let connection = Ref(std::mem::replace(&mut self.connection.0, ptr::null_mut()));
        release(services, connection);
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if !self.connection.0.is_null() {
            self.release();
        }
    }
}

/// Frees each registration (its goodbye goes out), then the connection.
fn release(services: Vec<Ref>, connection: Ref) {
    for service in services {
        // SAFETY: a registration made on `connection`, freed once.
        unsafe { DNSServiceRefDeallocate(service.0) };
    }
    if !connection.0.is_null() {
        // SAFETY: freed once, after its registrations.
        unsafe { DNSServiceRefDeallocate(connection.0) };
    }
}

/// Hands each reply from the responder to its callback until woken through
/// `wake`, or until the connection fails.
fn process_replies(connection: Ref, socket: c_int, wake: OwnedFd) {
    loop {
        let mut fds = [
            libc::pollfd {
                fd: socket,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: two pollfds in a local array.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            tracing::warn!("mDNS reply thread: poll failed");
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        if fds[0].revents != 0 {
            // SAFETY: the connection is live until this thread is joined.
            let result = unsafe { DNSServiceProcessResult(connection.0) };
            if result != K_DNS_SERVICE_ERR_NO_ERROR {
                tracing::warn!(code = result, "the system mDNS responder went away");
                return;
            }
        }
    }
}

unsafe extern "C" fn on_register(
    _sd_ref: DnsServiceRef,
    flags: DnsServiceFlags,
    error: DnsServiceErrorType,
    name: *const c_char,
    _regtype: *const c_char,
    _domain: *const c_char,
    _context: *mut c_void,
) {
    if error != K_DNS_SERVICE_ERR_NO_ERROR {
        tracing::warn!(code = error, "mDNS registration failed");
        return;
    }
    if flags & K_DNS_SERVICE_FLAGS_ADD != 0 && !name.is_null() {
        // SAFETY: the responder passes a NUL-terminated name, valid for
        // this call.
        let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        tracing::info!(name = %name, "registered with the system mDNS responder");
    }
}

fn check(result: DnsServiceErrorType) -> Result<(), AdvertiseError> {
    if result == K_DNS_SERVICE_ERR_NO_ERROR {
        Ok(())
    } else {
        Err(AdvertiseError::Responder(format!(
            "DNSServiceRegister failed ({result})"
        )))
    }
}

fn c_string(text: &str) -> Result<CString, AdvertiseError> {
    CString::new(text).map_err(|_| AdvertiseError::Responder("a name holds a NUL".into()))
}

/// A pipe: (read end, write end).
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as c_int; 2];
    // SAFETY: an array of two fds to fill.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        // SAFETY: an fd we own; children shouldn't inherit it.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: both fds were just opened and are ours alone.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}
