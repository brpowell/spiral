//! Keeps the computer from falling asleep over a burn, which would cost the disc.

/// Holds off idle sleep until dropped. Closing the lid still puts a laptop to sleep.
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    activity:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
    /// The lock lasts as long as this is open.
    #[cfg(target_os = "linux")]
    _inhibitor: Option<zbus::zvariant::OwnedFd>,
    /// The request lasts as long as this is open.
    #[cfg(target_os = "windows")]
    _request: Option<std::os::windows::io::OwnedHandle>,
}

impl KeepAwake {
    #[cfg(target_os = "macos")]
    pub fn new() -> Self {
        use objc2_foundation::{ns_string, NSActivityOptions, NSProcessInfo};
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::IdleSystemSleepDisabled;
        Self {
            activity: NSProcessInfo::processInfo()
                .beginActivityWithOptions_reason(options, ns_string!("Burning a CD")),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn new() -> Self {
        // A system without logind burns all the same.
        let inhibitor = inhibit_sleep()
            .map_err(|err| eprintln!("cd burn: can't hold off sleep: {err}"))
            .ok();
        Self {
            _inhibitor: inhibitor,
        }
    }

    #[cfg(target_os = "windows")]
    pub fn new() -> Self {
        // Not worth giving up the burn for.
        let request = request_power()
            .map_err(|err| eprintln!("cd burn: can't hold off sleep: {err}"))
            .ok();
        Self { _request: request }
    }

    // There is no burning here, so there is nothing to stay awake for.
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    pub fn new() -> Self {
        Self {}
    }
}

/// Asks logind not to suspend, whether the desktop or an idle timer wants to.
#[cfg(target_os = "linux")]
fn inhibit_sleep() -> zbus::Result<zbus::zvariant::OwnedFd> {
    zbus::blocking::Connection::system()?
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &("sleep:idle", "Spiral", "Burning a CD", "block"),
        )?
        .body()
        .deserialize()
}

/// Asks Windows not to sleep when nobody uses the computer. `powercfg /requests` lists it.
#[cfg(target_os = "windows")]
fn request_power() -> windows::core::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::core::{w, PWSTR};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::{
        PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
    use windows::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };

    let context = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            // Windows only reads it.
            SimpleReasonString: PWSTR(w!("Burning a CD").as_ptr().cast_mut()),
        },
    };
    unsafe {
        // Ours alone, and closed once.
        let request = OwnedHandle::from_raw_handle(PowerCreateRequest(&context)?.0);
        PowerSetRequest(HANDLE(request.as_raw_handle()), PowerRequestSystemRequired)?;
        Ok(request)
    }
}

#[cfg(target_os = "macos")]
impl Drop for KeepAwake {
    fn drop(&mut self) {
        // The token came from `beginActivity` and is ended once.
        unsafe { objc2_foundation::NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    #[test]
    fn windows_takes_the_power_request() {
        super::request_power().unwrap();
    }
}
