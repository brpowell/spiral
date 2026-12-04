//! Platforms without a system mDNS responder Spiral can use yet, Linux
//! included. Avahi would do, but no small, maintained crate binds it without
//! its development headers at build time. Discovery is only a hint: devices
//! still find the host through the addresses in the pairing invite.

use super::bonjour::{AdvertiseError, Service};
use std::sync::Once;
use std::time::Duration;

/// Never made: [`start`](Registration::start) always fails.
pub(super) enum Registration {}

impl Registration {
    pub fn start(_service: &Service) -> Result<Self, AdvertiseError> {
        static LOGGED: Once = Once::new();
        LOGGED.call_once(|| {
            tracing::info!(
                "Bonjour advertising isn't supported on this platform yet; not advertising"
            );
        });
        Err(AdvertiseError::Unsupported)
    }

    pub fn stop(self, _bound: Duration) {
        match self {}
    }

    pub fn stop_detached(self) {
        match self {}
    }
}
