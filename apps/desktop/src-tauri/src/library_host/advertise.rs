//! Announcing the running host on the LAN over Bonjour.
//!
//! Discovery is only a hint: it helps a paired device find the host's
//! address after it changes. Devices trust the host only by the key pinned
//! when they paired, checked in the TLS handshake, never by an
//! advertisement. A failure to advertise is logged and the host serves
//! anyway.

use spiral_host_api::{AdvertiseConfig, Advertiser};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// What the running host announces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    /// The host's display name, the instance name.
    pub name: String,
    pub port: u16,
    /// The host key's pin. Only a short hint of it is advertised.
    pub spki_sha256: [u8; 32],
    /// Whether the host listens on IPv6 too.
    pub v6: bool,
}

/// Starts advertising when the host starts. [`LibraryHost`](super::LibraryHost)
/// stops the returned handle on every stop, restart and quit.
pub trait HostAdvertiser: Send + Sync + 'static {
    /// `None` if it couldn't start; it logs why.
    fn start(&self, ad: &Advertisement) -> Option<Box<dyn Advertising>>;
}

/// A running advertisement.
pub trait Advertising: Send + 'static {
    /// Unregisters with a goodbye. Blocks, briefly: well within the drain.
    fn stop(self: Box<Self>);
}

/// Advertises over Bonjour through the system's mDNS responder, as
/// `_spiral._tcp`. Not on Linux yet: there it logs that and serves anyway.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bonjour;

impl HostAdvertiser for Bonjour {
    fn start(&self, ad: &Advertisement) -> Option<Box<dyn Advertising>> {
        let mut listen = vec![IpAddr::V4(Ipv4Addr::UNSPECIFIED)];
        if ad.v6 {
            listen.push(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        }
        let config = AdvertiseConfig {
            name: ad.name.clone(),
            port: ad.port,
            spki_sha256: ad.spki_sha256,
            listen,
        };
        match Advertiser::start(&config) {
            Ok(advertiser) => Some(Box::new(advertiser)),
            Err(e) => {
                eprintln!("library host: not advertising on the LAN: {e}");
                None
            }
        }
    }
}

impl Advertising for Advertiser {
    fn stop(self: Box<Self>) {
        Advertiser::stop(*self);
    }
}
