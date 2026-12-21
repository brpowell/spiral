//! Keeps the computer from falling asleep over a burn, which would cost the disc.

/// Holds off idle sleep until dropped. Closing the lid still puts a laptop to sleep.
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    activity:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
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

    // Linux and Windows can't burn yet, so there is nothing to stay awake for.
    #[cfg(not(target_os = "macos"))]
    pub fn new() -> Self {
        Self {}
    }
}

#[cfg(target_os = "macos")]
impl Drop for KeepAwake {
    fn drop(&mut self) {
        // The token came from `beginActivity` and is ended once.
        unsafe { objc2_foundation::NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}
