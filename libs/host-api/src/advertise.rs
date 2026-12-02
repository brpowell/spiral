//! Advertising a running host over Bonjour (mDNS/DNS-SD).
//!
//! Discovery is only a hint. It helps a paired client find its host's
//! current address, say after a DHCP change. Anyone on the LAN can advertise
//! any name with any TXT records, so a client never trusts an advertisement:
//! it trusts the host only if the key in the TLS handshake matches the pin it
//! saved when it paired (see [`HostIdentity::spki_sha256`]).
//!
//! The service type, TXT records and pin hint are defined in
//! [`spiral_sync::discovery`], which clients link too. [`txt_records`] builds
//! the records; the `Advertiser` (cargo feature `bonjour`) publishes them.
//!
//! The `Advertiser` registers the service with the operating system's own
//! mDNS responder and never reads LAN mDNS traffic itself:
//!
//! - macOS: `DNSServiceRegister` (`dns_sd.h`, in libSystem).
//! - Windows 10 1809 and later: `DnsServiceRegister` (dnsapi).
//! - Elsewhere, Linux included: not supported yet; `start` returns
//!   `AdvertiseError::Unsupported`. Devices still find the host through the
//!   addresses in the pairing invite.
//!
//! [`HostIdentity::spki_sha256`]: crate::HostIdentity::spki_sha256

use spiral_sync::discovery::{pin_hint, DISCOVERY_VERSION, TXT_PIN_HINT, TXT_VERSION};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The TXT records a host advertises: `v` and the pin hint, nothing else.
/// Nothing in them names the user; only the instance name, the host's
/// display name, does.
pub fn txt_records(spki_sha256: &[u8; 32]) -> [(&'static str, String); 2] {
    [
        (TXT_VERSION, DISCOVERY_VERSION.to_string()),
        (TXT_PIN_HINT, pin_hint(spki_sha256)),
    ]
}

/// The longest instance name DNS allows: one label, 63 bytes.
pub const MAX_INSTANCE_NAME_BYTES: usize = 63;

/// `name` cut to at most [`MAX_INSTANCE_NAME_BYTES`] bytes on a character
/// boundary, trimmed, or `"Spiral"` if nothing is left.
pub fn instance_name(name: &str) -> String {
    let name = name.trim();
    let mut end = name.len().min(MAX_INSTANCE_NAME_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = name[..end].trim_end();
    if name.is_empty() {
        "Spiral".to_string()
    } else {
        name.to_string()
    }
}

/// The TXT records as DNS TXT RDATA: each `key=value` behind its length
/// byte, as `DNSServiceRegister` takes them.
pub fn txt_record_data(spki_sha256: &[u8; 32]) -> Vec<u8> {
    let mut data = Vec::new();
    for (key, value) in txt_records(spki_sha256) {
        let entry = format!("{key}={value}");
        // Both entries are a few bytes: far below the 255-byte limit.
        data.push(u8::try_from(entry.len()).expect("a TXT entry fits in 255 bytes"));
        data.extend_from_slice(entry.as_bytes());
    }
    data
}

/// Whether a device on the LAN could reach the host at `ip`: not loopback,
/// unspecified, multicast or link-local (a link-local address needs a scope
/// id a device can't use).
pub fn is_lan_address(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified() && !v4.is_multicast()
        }
        IpAddr::V6(v6) => {
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

/// One address of one network interface, as the advertiser sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub name: String,
    /// The OS's interface index. Interfaces without one are skipped.
    pub index: Option<u32>,
    pub ip: IpAddr,
    /// A point-to-point link, such as a VPN tunnel.
    pub point_to_point: bool,
}

/// An interface the host advertises on, with its first LAN address of each
/// family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanInterface {
    pub name: String,
    pub index: u32,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

/// Interface name prefixes of tunnels and VPNs, which some don't flag as
/// point-to-point: macOS `utun`, `ipsec`, `gif`, `stf`; WireGuard, ZeroTier,
/// Tailscale; TUN/TAP and PPP.
const TUNNEL_PREFIXES: &[&str] = &[
    "utun",
    "tun",
    "tap",
    "ppp",
    "ipsec",
    "gif",
    "stf",
    "wg",
    "zt",
    "tailscale",
];

fn is_tunnel(address: &InterfaceAddress) -> bool {
    let name = address.name.to_ascii_lowercase();
    address.point_to_point
        || TUNNEL_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Whether devices should be given `address`: a LAN address (see
/// [`is_lan_address`]) on an interface that is no tunnel or VPN. The one
/// filter for what the host advertises on ([`lan_interfaces`]) and what its
/// pairing and reconnect codes list ([`lan_addresses`]).
pub fn is_lan_interface_address(address: &InterfaceAddress) -> bool {
    is_lan_address(&address.ip) && !is_tunnel(address)
}

/// Whether a listener in `listen` serves `ip`. An unspecified listener
/// (`0.0.0.0`, `::`) serves every address of its family; any other serves
/// its own address.
fn is_served(listen: &[IpAddr], ip: &IpAddr) -> bool {
    listen
        .iter()
        .any(|l| l == ip || (l.is_unspecified() && l.is_ipv4() == ip.is_ipv4()))
}

/// The addresses a pairing or reconnect code lists: every address that
/// passes [`is_lan_interface_address`] and that a listener in `listen`
/// serves, in the order given, without repeats. Never loopback,
/// link-local, a tunnel's or a VPN's.
pub fn lan_addresses(listen: &[IpAddr], addresses: &[InterfaceAddress]) -> Vec<IpAddr> {
    let mut picked: Vec<IpAddr> = Vec::new();
    for address in addresses {
        if is_lan_interface_address(address)
            && is_served(listen, &address.ip)
            && !picked.contains(&address.ip)
        {
            picked.push(address.ip);
        }
    }
    picked
}

/// Every address of every interface, from the OS.
#[cfg(feature = "bonjour")]
pub fn system_interface_addresses() -> Vec<InterfaceAddress> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| InterfaceAddress {
            ip: interface.ip(),
            index: interface.index,
            point_to_point: interface.is_p2p(),
            name: interface.name,
        })
        .collect()
}

/// The interfaces to advertise on: those holding an address that passes
/// [`is_lan_interface_address`] and that a listener in `listen` serves,
/// leaving out loopback, tunnels and VPNs. An unspecified listener (`0.0.0.0`, `::`)
/// serves every address of its family; any other serves its own address.
/// Sorted by index.
pub fn lan_interfaces(listen: &[IpAddr], addresses: &[InterfaceAddress]) -> Vec<LanInterface> {
    let mut interfaces: Vec<LanInterface> = Vec::new();
    for address in addresses {
        let Some(index) = address.index.filter(|&index| index != 0) else {
            continue;
        };
        if !is_lan_interface_address(address) || !is_served(listen, &address.ip) {
            continue;
        }
        let at = match interfaces.iter().position(|i| i.index == index) {
            Some(at) => at,
            None => {
                interfaces.push(LanInterface {
                    name: address.name.clone(),
                    index,
                    v4: None,
                    v6: None,
                });
                interfaces.len() - 1
            }
        };
        let interface = &mut interfaces[at];
        match address.ip {
            IpAddr::V4(v4) => {
                interface.v4.get_or_insert(v4);
            }
            IpAddr::V6(v6) => {
                interface.v6.get_or_insert(v6);
            }
        }
    }
    interfaces.sort_by_key(|i| i.index);
    interfaces
}

#[cfg(feature = "bonjour")]
pub use bonjour::{AdvertiseConfig, AdvertiseError, Advertiser, ADVERTISE_STOP_TIMEOUT};

#[cfg(feature = "bonjour")]
mod bonjour {
    use super::{instance_name, lan_interfaces, system_interface_addresses, LanInterface};
    use spiral_sync::discovery::SERVICE_TYPE;
    use std::fmt;
    use std::net::IpAddr;
    use std::time::Duration;

    #[cfg(target_os = "macos")]
    use super::dns_sd as system;
    #[cfg(not(any(target_os = "macos", windows)))]
    use super::unsupported as system;
    #[cfg(windows)]
    use super::windows as system;

    /// The longest [`Advertiser::stop`] takes.
    pub const ADVERTISE_STOP_TIMEOUT: Duration = Duration::from_secs(1);

    /// What to advertise.
    #[derive(Debug, Clone)]
    pub struct AdvertiseConfig {
        /// The host's display name, such as the computer's name. It becomes the
        /// instance name, cut to 63 bytes. If another service on the LAN has
        /// it, the system's responder appends " (2)" and so on, and the new
        /// name is logged.
        pub name: String,
        /// The TCP port the host serves on.
        pub port: u16,
        /// The host key's pin; only its [`pin_hint`](spiral_sync::discovery::pin_hint)
        /// is advertised.
        pub spki_sha256: [u8; 32],
        /// The addresses the host's listeners are bound to. It advertises on
        /// the interfaces that hold a LAN address they serve (see
        /// [`lan_interfaces`](super::lan_interfaces)): never loopback, VPNs
        /// or tunnels.
        pub listen: Vec<IpAddr>,
    }

    /// Why advertising didn't start. The host serves either way.
    #[derive(Debug)]
    pub enum AdvertiseError {
        /// The host listens on loopback only, so there is nothing to
        /// advertise on the LAN.
        LoopbackOnly,
        /// No interface holds a LAN address the host listens on.
        NoLanInterface,
        /// This platform has no system mDNS responder Spiral can use yet.
        Unsupported,
        /// The system's mDNS responder refused, such as when it isn't running.
        Responder(String),
    }

    impl fmt::Display for AdvertiseError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                AdvertiseError::LoopbackOnly => {
                    f.write_str("the host listens on loopback only; nothing to advertise")
                }
                AdvertiseError::NoLanInterface => {
                    f.write_str("no network interface has a LAN address the host listens on")
                }
                AdvertiseError::Unsupported => {
                    f.write_str("advertising isn't supported on this platform yet")
                }
                AdvertiseError::Responder(e) => write!(f, "system mDNS responder: {e}"),
            }
        }
    }

    impl std::error::Error for AdvertiseError {}

    /// What the system responder is asked to register, on each interface.
    pub(super) struct Service {
        /// The instance name, already cut to one label.
        pub instance: String,
        #[cfg(any(target_os = "macos", windows))]
        pub port: u16,
        #[cfg(any(target_os = "macos", windows))]
        pub spki_sha256: [u8; 32],
        pub interfaces: Vec<LanInterface>,
    }

    /// Advertises a running host as [`SERVICE_TYPE`] until it is stopped or
    /// dropped. See the [module docs](super): this is a hint, never identity.
    ///
    /// The system's mDNS responder publishes the records and answers queries;
    /// this process never reads mDNS traffic. The interfaces are picked when
    /// it starts: restart it to follow a network change. A host should log a
    /// failure to start and serve anyway.
    pub struct Advertiser {
        registration: Option<system::Registration>,
        fullname: String,
    }

    impl fmt::Debug for Advertiser {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Advertiser")
                .field("fullname", &self.fullname)
                .finish_non_exhaustive()
        }
    }

    impl Advertiser {
        /// Starts advertising. Doesn't block on the network: the system's
        /// responder probes and announces on its own.
        pub fn start(config: &AdvertiseConfig) -> Result<Self, AdvertiseError> {
            if config.listen.iter().all(IpAddr::is_loopback) {
                return Err(AdvertiseError::LoopbackOnly);
            }
            let interfaces = lan_interfaces(&config.listen, &system_interface_addresses());
            if interfaces.is_empty() {
                return Err(AdvertiseError::NoLanInterface);
            }
            let service = Service {
                instance: instance_name(&config.name),
                #[cfg(any(target_os = "macos", windows))]
                port: config.port,
                #[cfg(any(target_os = "macos", windows))]
                spki_sha256: config.spki_sha256,
                interfaces,
            };
            let names: Vec<&str> = service.interfaces.iter().map(|i| i.name.as_str()).collect();
            let registration = system::Registration::start(&service)?;
            let fullname = format!("{}.{SERVICE_TYPE}.local.", service.instance);
            tracing::info!(
                service = %fullname,
                port = config.port,
                interfaces = ?names,
                "advertising over Bonjour"
            );
            Ok(Advertiser {
                registration: Some(registration),
                fullname,
            })
        }

        /// The full service name, such as `Studio Mac._spiral._tcp.local.`, as
        /// asked for (a conflict on the LAN may rename it; that is logged).
        pub fn fullname(&self) -> &str {
            &self.fullname
        }

        /// Unregisters, so the system's responder sends goodbye packets and
        /// browsers drop the host at once. Blocks for at most
        /// [`ADVERTISE_STOP_TIMEOUT`].
        pub fn stop(mut self) {
            if let Some(registration) = self.registration.take() {
                registration.stop(ADVERTISE_STOP_TIMEOUT);
                tracing::info!(service = %self.fullname, "stopped advertising");
            }
        }
    }

    impl Drop for Advertiser {
        /// Without [`stop`](Advertiser::stop): unregisters without waiting.
        /// The goodbye still goes out.
        fn drop(&mut self) {
            if let Some(registration) = self.registration.take() {
                registration.stop_detached();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::{Ipv4Addr, Ipv6Addr};

        #[test]
        fn loopback_only_is_refused_before_anything_is_registered() {
            let config = AdvertiseConfig {
                name: "Test".into(),
                port: 47474,
                spki_sha256: [1; 32],
                listen: vec![
                    IpAddr::V4(Ipv4Addr::LOCALHOST),
                    IpAddr::V6(Ipv6Addr::LOCALHOST),
                ],
            };
            assert!(matches!(
                Advertiser::start(&config),
                Err(AdvertiseError::LoopbackOnly)
            ));
        }

        #[cfg(not(any(target_os = "macos", windows)))]
        #[test]
        fn unsupported_platforms_say_so() {
            let config = AdvertiseConfig {
                name: "Test".into(),
                port: 47474,
                spki_sha256: [1; 32],
                listen: vec![IpAddr::V4(Ipv4Addr::UNSPECIFIED)],
            };
            // A runner without a LAN interface stops one step earlier.
            assert!(matches!(
                Advertiser::start(&config),
                Err(AdvertiseError::Unsupported | AdvertiseError::NoLanInterface)
            ));
        }
    }
}

#[cfg(all(feature = "bonjour", target_os = "macos"))]
mod dns_sd;
#[cfg(all(feature = "bonjour", not(any(target_os = "macos", windows))))]
mod unsupported;
#[cfg(all(feature = "bonjour", windows))]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;
    use spiral_sync::discovery::PIN_HINT_BYTES;

    #[test]
    fn txt_holds_the_version_and_the_pin_hint_only() {
        let mut pin = [0u8; 32];
        for (i, byte) in pin.iter_mut().enumerate() {
            *byte = i as u8;
        }
        let records = txt_records(&pin);
        assert_eq!(records[0], ("v", "1".to_string()));
        assert_eq!(records[1].0, "ph");
        assert_eq!(records[1].1, "AAECAwQFBgc");
        assert_eq!(records[1].1, pin_hint(&pin));
        // The hint is far shorter than the pin: 8 of its 32 bytes.
        assert_eq!(PIN_HINT_BYTES, 8);
    }

    #[test]
    fn instance_names_fit_one_dns_label() {
        assert_eq!(instance_name("  Studio Mac "), "Studio Mac");
        assert_eq!(instance_name("   "), "Spiral");
        let long = "é".repeat(40); // 80 bytes
        let cut = instance_name(&long);
        assert!(cut.len() <= MAX_INSTANCE_NAME_BYTES);
        assert_eq!(cut, "é".repeat(31));
        assert_eq!(instance_name(&"a".repeat(70)).len(), 63);
    }

    #[test]
    fn txt_record_data_is_length_prefixed_entries() {
        let mut pin = [0u8; 32];
        for (i, byte) in pin.iter_mut().enumerate() {
            *byte = i as u8;
        }
        assert_eq!(txt_record_data(&pin), b"\x03v=1\x0eph=AAECAwQFBgc".to_vec());
    }

    fn address(name: &str, index: u32, ip: &str) -> InterfaceAddress {
        InterfaceAddress {
            name: name.into(),
            index: Some(index),
            ip: ip.parse().unwrap(),
            point_to_point: false,
        }
    }

    fn any() -> Vec<IpAddr> {
        vec![
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ]
    }

    #[test]
    fn lan_interfaces_leave_out_loopback_link_local_and_tunnels() {
        let addresses = [
            address("lo0", 1, "127.0.0.1"),
            address("lo0", 1, "::1"),
            address("lo0", 1, "fe80::1"),
            address("en0", 4, "fe80::1c2b:3c4d:5e6f:7a8b"),
            address("en0", 4, "192.168.1.20"),
            address("en0", 4, "fd12:3456::20"),
            address("en0", 4, "192.168.1.21"),
            address("utun3", 17, "100.64.0.5"),
            address("wg0", 18, "10.8.0.2"),
            address("awdl0", 11, "fe80::aa"),
            InterfaceAddress {
                point_to_point: true,
                ..address("ppp0", 20, "10.0.0.9")
            },
            InterfaceAddress {
                index: None,
                ..address("en9", 0, "192.168.2.2")
            },
            address("en1", 6, "10.0.1.7"),
        ];
        let picked = lan_interfaces(&any(), &addresses);
        assert_eq!(
            picked,
            vec![
                LanInterface {
                    name: "en0".into(),
                    index: 4,
                    v4: Some("192.168.1.20".parse().unwrap()),
                    v6: Some("fd12:3456::20".parse().unwrap()),
                },
                LanInterface {
                    name: "en1".into(),
                    index: 6,
                    v4: Some("10.0.1.7".parse().unwrap()),
                    v6: None,
                },
            ]
        );
    }

    #[test]
    fn lan_interfaces_follow_the_listeners() {
        let addresses = [
            address("en0", 4, "192.168.1.20"),
            address("en0", 4, "fd12:3456::20"),
            address("en1", 6, "10.0.1.7"),
        ];
        // IPv4 only: no IPv6 address is collected.
        let v4_only = lan_interfaces(&[IpAddr::V4(Ipv4Addr::UNSPECIFIED)], &addresses);
        assert_eq!(v4_only.len(), 2);
        assert!(v4_only.iter().all(|i| i.v6.is_none()));
        // One address: only the interface that holds it.
        let one = lan_interfaces(&["10.0.1.7".parse().unwrap()], &addresses);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "en1");
        // Loopback, or an address no interface holds: nothing.
        assert!(lan_interfaces(&[IpAddr::V4(Ipv4Addr::LOCALHOST)], &addresses).is_empty());
        assert!(lan_interfaces(&["10.9.9.9".parse().unwrap()], &addresses).is_empty());
        assert!(lan_interfaces(&[], &addresses).is_empty());
    }

    #[test]
    fn codes_list_lan_addresses_and_never_a_tunnel_or_vpn() {
        let addresses = [
            address("lo0", 1, "127.0.0.1"),
            address("lo0", 1, "::1"),
            address("en0", 4, "fe80::1c2b:3c4d:5e6f:7a8b"),
            address("en0", 4, "192.168.1.20"),
            address("en0", 4, "fd12:3456::20"),
            address("en0", 4, "2001:db8::20"),
            address("en0", 4, "169.254.3.4"),
            // The Xcode / CoreDevice tunnel the iPhone run found.
            address("utun8", 23, "fd47:e12a:4236::2"),
            address("utun3", 17, "100.64.0.5"),
            address("wg0", 18, "10.8.0.2"),
            address("tailscale0", 19, "100.100.1.1"),
            InterfaceAddress {
                point_to_point: true,
                ..address("vpn0", 20, "10.0.0.9")
            },
            address("en1", 6, "10.0.1.7"),
            // A second interface on the same network repeats nothing.
            address("en2", 7, "10.0.1.7"),
        ];
        let ips =
            |list: &[&str]| -> Vec<IpAddr> { list.iter().map(|ip| ip.parse().unwrap()).collect() };
        assert_eq!(
            lan_addresses(&any(), &addresses),
            ips(&["192.168.1.20", "fd12:3456::20", "2001:db8::20", "10.0.1.7"])
        );
        assert_eq!(
            lan_addresses(&[IpAddr::V4(Ipv4Addr::UNSPECIFIED)], &addresses),
            ips(&["192.168.1.20", "10.0.1.7"])
        );
        assert!(lan_addresses(&[IpAddr::V4(Ipv4Addr::LOCALHOST)], &addresses).is_empty());
        for address in &addresses[..3] {
            assert!(!is_lan_interface_address(address), "{address:?}");
        }
        for address in &addresses[6..12] {
            assert!(!is_lan_interface_address(address), "{address:?}");
        }
    }

    #[test]
    fn lan_addresses_are_routable_unicast() {
        for ip in ["192.168.1.2", "10.0.0.1", "fd00::1", "2001:db8::1"] {
            assert!(is_lan_address(&ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "224.0.0.251",
            "::1",
            "::",
            "fe80::1",
            "ff02::fb",
        ] {
            assert!(!is_lan_address(&ip.parse().unwrap()), "{ip}");
        }
    }
}
