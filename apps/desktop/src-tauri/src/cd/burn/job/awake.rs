//! Keeps the computer from falling asleep over a burn, which would cost the disc.

/// Holds off idle sleep until dropped. Closing the lid still puts a laptop to sleep.
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    activity:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
    /// The lock lasts as long as this is open.
    #[cfg(target_os = "linux")]
    _inhibitor: Option<zbus::zvariant::OwnedFd>,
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

    // Windows can't burn yet, so there is nothing to stay awake for.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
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

#[cfg(target_os = "macos")]
impl Drop for KeepAwake {
    fn drop(&mut self) {
        // The token came from `beginActivity` and is ended once.
        unsafe { objc2_foundation::NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}
