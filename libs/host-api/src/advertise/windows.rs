//! Windows 10 1809 and later: registers with the system's mDNS responder
//! through `DnsServiceRegister` (dnsapi), once per interface. Completions
//! arrive on a system thread; `DnsServiceDeRegister` has the responder send
//! the goodbye.

use super::bonjour::{AdvertiseError, Service};
use super::{txt_records, LanInterface};
use spiral_sync::discovery::SERVICE_TYPE;
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::DNS_REQUEST_PENDING;
use windows_sys::Win32::NetworkManagement::Dns::{
    DnsServiceConstructInstance, DnsServiceDeRegister, DnsServiceFreeInstance, DnsServiceRegister,
    DNS_QUERY_REQUEST_VERSION1, DNS_SERVICE_INSTANCE, DNS_SERVICE_REGISTER_REQUEST, IP6_ADDRESS,
};

/// One interface's registration. The request, the instance it points to
/// and the context the completion callback gets stay alive until both of
/// its completions have arrived (register, then deregister); if one never
/// does, they are leaked rather than freed under the callback.
struct One {
    request: Box<DNS_SERVICE_REGISTER_REQUEST>,
    /// Owned by `request`: freed with `DnsServiceFreeInstance`.
    instance: *mut DNS_SERVICE_INSTANCE,
    /// The callback's context: a `Box<Sender<u32>>` turned into a pointer.
    context: *mut Sender<u32>,
    completions: Receiver<u32>,
}

// SAFETY: the raw pointers are owned by `One` and only touched by the thread
// that holds it, or by dnsapi's callback through `context`, a `Sender`.
unsafe impl Send for One {}

pub(super) struct Registration {
    registrations: Vec<One>,
}

impl Registration {
    pub fn start(service: &Service) -> Result<Self, AdvertiseError> {
        let mut registrations = Vec::with_capacity(service.interfaces.len());
        for interface in &service.interfaces {
            match register(service, interface) {
                Ok(one) => registrations.push(one),
                Err(e) => {
                    Registration { registrations }.stop(Duration::from_millis(200));
                    return Err(e);
                }
            }
        }
        Ok(Registration { registrations })
    }

    /// Deregisters each interface and waits, within `bound`, for the
    /// responder to confirm, so the memory it uses can be freed.
    pub fn stop(self, bound: Duration) {
        let deadline = Instant::now() + bound;
        for one in self.registrations {
            one.deregister(deadline);
        }
    }

    /// Like [`stop`](Self::stop), on a thread of its own.
    pub fn stop_detached(self) {
        let spawned = std::thread::Builder::new()
            .name("spiral-dns-deregister".into())
            .spawn(move || self.stop(super::bonjour::ADVERTISE_STOP_TIMEOUT));
        if let Err(e) = spawned {
            tracing::warn!("mDNS deregister thread: {e}");
        }
    }
}

fn register(service: &Service, interface: &LanInterface) -> Result<One, AdvertiseError> {
    let instance_name = wide(&format!("{}.{SERVICE_TYPE}.local", service.instance));
    let host_name = wide(&host_name(&service.spki_sha256));
    let records = txt_records(&service.spki_sha256);
    let keys: Vec<Vec<u16>> = records.iter().map(|(key, _)| wide(key)).collect();
    let values: Vec<Vec<u16>> = records.iter().map(|(_, value)| wide(value)).collect();
    let key_ptrs: Vec<*const u16> = keys.iter().map(|key| key.as_ptr()).collect();
    let value_ptrs: Vec<*const u16> = values.iter().map(|value| value.as_ptr()).collect();
    // IP4_ADDRESS is the address in network byte order, read as a DWORD.
    let ip4 = interface.v4.map(|v4| u32::from_ne_bytes(v4.octets()));
    let ip6 = interface.v6.map(|v6| IP6_ADDRESS {
        IP6Byte: v6.octets(),
    });

    // SAFETY: every pointer is to a NUL-terminated string or a value that
    // outlives the call, which copies them into the instance it returns.
    let instance = unsafe {
        DnsServiceConstructInstance(
            instance_name.as_ptr(),
            host_name.as_ptr(),
            ip4.as_ref().map_or(ptr::null(), ptr::from_ref),
            ip6.as_ref().map_or(ptr::null(), ptr::from_ref),
            service.port,
            0,
            0,
            records.len() as u32,
            key_ptrs.as_ptr(),
            value_ptrs.as_ptr(),
        )
    };
    if instance.is_null() {
        return Err(AdvertiseError::Responder(
            "DnsServiceConstructInstance failed".into(),
        ));
    }

    let (sender, completions) = channel();
    let context = Box::into_raw(Box::new(sender));
    let request = Box::new(DNS_SERVICE_REGISTER_REQUEST {
        Version: DNS_QUERY_REQUEST_VERSION1,
        InterfaceIndex: interface.index,
        pServiceInstance: instance,
        pRegisterCompletionCallback: Some(on_complete),
        pQueryContext: context.cast::<c_void>(),
        hCredentials: ptr::null_mut(),
        unicastEnabled: 0,
    });
    // SAFETY: the request and what it points to live in `One` until the
    // completions arrive.
    let status = unsafe { DnsServiceRegister(&*request, ptr::null_mut()) };
    if status != DNS_REQUEST_PENDING as u32 {
        // Refused at once: no callback will come.
        // SAFETY: made above, used by nothing else.
        unsafe {
            DnsServiceFreeInstance(instance);
            drop(Box::from_raw(context));
        }
        return Err(AdvertiseError::Responder(format!(
            "DnsServiceRegister failed ({status})"
        )));
    }
    Ok(One {
        request,
        instance,
        context,
        completions,
    })
}

impl One {
    fn deregister(self, deadline: Instant) {
        // SAFETY: the request registered above, still alive.
        let status = unsafe { DnsServiceDeRegister(&*self.request, ptr::null_mut()) };
        // The register completion always comes; the deregister one only
        // when the call is pending.
        let expected = if status == DNS_REQUEST_PENDING as u32 {
            2
        } else {
            tracing::warn!(status, "DnsServiceDeRegister failed");
            1
        };
        let mut seen = 0;
        while seen < expected {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.completions.recv_timeout(left) {
                Ok(_) => seen += 1,
                Err(_) => break,
            }
        }
        if seen < expected {
            tracing::warn!("the system mDNS responder didn't confirm in time; leaking the request");
            std::mem::forget(self);
            return;
        }
        // SAFETY: both completions arrived: dnsapi is done with all of it.
        unsafe {
            DnsServiceFreeInstance(self.instance);
            drop(Box::from_raw(self.context));
        }
        drop(self.request);
    }
}

/// Called by dnsapi on its own thread when a register or deregister
/// completes.
unsafe extern "system" fn on_complete(
    status: u32,
    context: *const c_void,
    instance: *const DNS_SERVICE_INSTANCE,
) {
    if status != 0 {
        tracing::warn!(status, "mDNS registration with the system responder failed");
    }
    if !instance.is_null() {
        // SAFETY: the instance passed to a completion is the callee's to free.
        unsafe { DnsServiceFreeInstance(instance) };
    }
    if !context.is_null() {
        // SAFETY: `context` is the `Sender` boxed in `register`, alive
        // until its completions have arrived.
        let sender = unsafe { &*context.cast::<Sender<u32>>() };
        let _ = sender.send(status);
    }
}

/// The SRV target, unique to this host key and naming no one:
/// `spiral-<first 4 bytes of the pin, hex>.local`. The responder answers
/// for it with the interface's addresses.
fn host_name(spki_sha256: &[u8; 32]) -> String {
    let hex: String = spki_sha256[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("spiral-{hex}.local")
}

/// `text` as a NUL-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
