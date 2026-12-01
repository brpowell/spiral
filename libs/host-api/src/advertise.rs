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
//! [`HostIdentity::spki_sha256`]: crate::HostIdentity::spki_sha256

use spiral_sync::discovery::{pin_hint, DISCOVERY_VERSION, TXT_PIN_HINT, TXT_VERSION};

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

#[cfg(feature = "bonjour")]
pub use bonjour::{AdvertiseConfig, AdvertiseError, Advertiser, ADVERTISE_STOP_TIMEOUT};

#[cfg(feature = "bonjour")]
mod bonjour {
    use super::{instance_name, txt_records};
    use mdns_sd::{DaemonEvent, IfKind, ServiceDaemon, ServiceInfo};
    use spiral_sync::discovery::SERVICE_TYPE;
    use std::fmt;
    use std::net::IpAddr;
    use std::time::{Duration, Instant};

    /// The longest [`Advertiser::stop`] takes.
    pub const ADVERTISE_STOP_TIMEOUT: Duration = Duration::from_secs(1);

    /// The daemon sends each goodbye twice, the second 120 ms after the first,
    /// in case a peer missed it. Stop waits this long so the repeat goes out.
    const GOODBYE_REPEAT: Duration = Duration::from_millis(150);

    /// What to advertise.
    #[derive(Debug, Clone)]
    pub struct AdvertiseConfig {
        /// The host's display name, such as the computer's name. It becomes the
        /// instance name, cut to 63 bytes. If another service on the LAN has
        /// it, the daemon appends " (2)" and so on, and logs the new name.
        pub name: String,
        /// The TCP port the host serves on.
        pub port: u16,
        /// The host key's pin; only its [`pin_hint`](spiral_sync::discovery::pin_hint)
        /// is advertised.
        pub spki_sha256: [u8; 32],
        /// The addresses the host's listeners are bound to. An unspecified
        /// address (`0.0.0.0`, `::`) advertises on every interface of that
        /// family; any other on the interface that has it. Loopback is never
        /// advertised.
        pub listen: Vec<IpAddr>,
    }

    /// Why advertising didn't start. The host serves either way.
    #[derive(Debug)]
    pub enum AdvertiseError {
        /// The host listens on loopback only, so there is nothing to
        /// advertise on the LAN.
        LoopbackOnly,
        /// The mDNS daemon refused, such as when it couldn't open its sockets.
        Mdns(mdns_sd::Error),
    }

    impl fmt::Display for AdvertiseError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                AdvertiseError::LoopbackOnly => {
                    f.write_str("the host listens on loopback only; nothing to advertise")
                }
                AdvertiseError::Mdns(e) => write!(f, "mDNS: {e}"),
            }
        }
    }

    impl std::error::Error for AdvertiseError {}

    impl From<mdns_sd::Error> for AdvertiseError {
        fn from(error: mdns_sd::Error) -> Self {
            AdvertiseError::Mdns(error)
        }
    }

    /// Advertises a running host as [`SERVICE_TYPE`] until it is stopped or
    /// dropped. See the [module docs](super): this is a hint, never identity.
    ///
    /// It runs its own mDNS responder thread (from `mdns-sd`), which follows
    /// interface and address changes by itself. A host should log a failure
    /// to start and serve anyway.
    pub struct Advertiser {
        daemon: Option<ServiceDaemon>,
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
        /// Starts advertising. Doesn't block on the network: the daemon probes
        /// and announces on its own thread.
        pub fn start(config: &AdvertiseConfig) -> Result<Self, AdvertiseError> {
            let interfaces = interfaces(&config.listen).ok_or(AdvertiseError::LoopbackOnly)?;
            let daemon = ServiceDaemon::new()?;
            let started = Self::register(&daemon, config, interfaces);
            match started {
                Ok(fullname) => Ok(Advertiser {
                    daemon: Some(daemon),
                    fullname,
                }),
                Err(e) => {
                    let _ = daemon.shutdown();
                    Err(e.into())
                }
            }
        }

        fn register(
            daemon: &ServiceDaemon,
            config: &AdvertiseConfig,
            interfaces: Vec<IfKind>,
        ) -> Result<String, mdns_sd::Error> {
            // Only the listeners' interfaces, never loopback. Later selections win.
            daemon.disable_interface(IfKind::All)?;
            daemon.enable_interface(interfaces)?;
            let mut loopback = vec![IfKind::LoopbackV4, IfKind::LoopbackV6];
            loopback.extend(loopback_interfaces().into_iter().map(IfKind::Name));
            daemon.disable_interface(loopback)?;
            log_events(daemon.monitor()?);

            let records = txt_records(&config.spki_sha256);
            let info = ServiceInfo::new(
                &format!("{SERVICE_TYPE}.local."),
                &instance_name(&config.name),
                &host_name(&config.spki_sha256),
                (),
                config.port,
                &records[..],
            )?
            .enable_addr_auto();
            let fullname = info.get_fullname().to_string();
            daemon.register(info)?;
            tracing::info!(service = %fullname, port = config.port, "advertising over Bonjour");
            Ok(fullname)
        }

        /// The full service name, such as `Studio Mac._spiral._tcp.local.`, as
        /// first registered (a conflict may rename it later).
        pub fn fullname(&self) -> &str {
            &self.fullname
        }

        /// Unregisters, sending goodbye packets so browsers drop the host at
        /// once, then stops the responder. Blocks for at most
        /// [`ADVERTISE_STOP_TIMEOUT`]; past that it gives up on a clean exit
        /// and lets the daemon thread finish alone.
        pub fn stop(mut self) {
            if let Some(daemon) = self.daemon.take() {
                stop_daemon(&daemon, &self.fullname, ADVERTISE_STOP_TIMEOUT);
            }
        }
    }

    impl Drop for Advertiser {
        /// Without [`stop`](Advertiser::stop): unregisters and shuts down
        /// without waiting. The goodbye still goes out once.
        fn drop(&mut self) {
            if let Some(daemon) = self.daemon.take() {
                let _ = daemon.unregister(&self.fullname);
                let _ = daemon.shutdown();
            }
        }
    }

    fn stop_daemon(daemon: &ServiceDaemon, fullname: &str, bound: Duration) {
        let deadline = Instant::now() + bound;
        let left = || deadline.saturating_duration_since(Instant::now());
        match daemon.unregister(fullname) {
            Ok(status) => {
                if status.recv_timeout(left()).is_ok() {
                    std::thread::sleep(GOODBYE_REPEAT.min(left()));
                } else {
                    tracing::warn!(service = %fullname, "mDNS unregister timed out");
                }
            }
            Err(e) => tracing::warn!(service = %fullname, "mDNS unregister: {e}"),
        }
        match daemon.shutdown() {
            Ok(done) => {
                if done.recv_timeout(left()).is_err() {
                    tracing::warn!("mDNS responder didn't stop in time");
                }
            }
            Err(e) => tracing::warn!("mDNS shutdown: {e}"),
        }
        tracing::info!(service = %fullname, "stopped advertising");
    }

    /// The daemon's interface selection for the listeners' addresses, or
    /// `None` if they are all loopback.
    fn interfaces(listen: &[IpAddr]) -> Option<Vec<IfKind>> {
        let kinds: Vec<IfKind> = listen
            .iter()
            .filter(|ip| !ip.is_loopback())
            .map(|ip| match ip {
                IpAddr::V4(v4) if v4.is_unspecified() => IfKind::IPv4,
                IpAddr::V6(v6) if v6.is_unspecified() => IfKind::IPv6,
                ip => IfKind::Addr(*ip),
            })
            .collect();
        (!kinds.is_empty()).then_some(kinds)
    }

    /// The names of interfaces with a loopback address. macOS's `lo0` also
    /// has `fe80::1`, which isn't a loopback address, so without these the
    /// IPv6 side would advertise on `lo0`.
    fn loopback_interfaces() -> Vec<String> {
        let mut names: Vec<String> = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|interface| interface.is_loopback())
            .map(|interface| interface.name)
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The SRV target, unique to this host key and naming no one:
    /// `spiral-<first 4 bytes of the pin, hex>.local.`. Not the computer's
    /// own host name, which the system's responder already owns.
    fn host_name(spki_sha256: &[u8; 32]) -> String {
        let hex: String = spki_sha256[..4]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("spiral-{hex}.local.")
    }

    /// Logs renames and errors from the daemon until it shuts down.
    fn log_events(events: mdns_sd::Receiver<DaemonEvent>) {
        let spawned = std::thread::Builder::new()
            .name("spiral-mdns-log".into())
            .spawn(move || {
                while let Ok(event) = events.recv() {
                    match event {
                        DaemonEvent::NameChange(change) => tracing::info!(
                            from = %change.original,
                            to = %change.new_name,
                            "mDNS name taken on the LAN; renamed"
                        ),
                        DaemonEvent::Error(e) => tracing::warn!("mDNS: {e}"),
                        _ => {}
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("mDNS event log thread: {e}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::{Ipv4Addr, Ipv6Addr};

        #[test]
        fn interfaces_follow_the_listeners_and_skip_loopback() {
            let all = interfaces(&[
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            ])
            .unwrap();
            assert!(matches!(all[..], [IfKind::IPv4, IfKind::IPv6]));

            let one: IpAddr = "192.168.1.20".parse().unwrap();
            let picked = interfaces(&[one, IpAddr::V4(Ipv4Addr::LOCALHOST)]).unwrap();
            assert!(matches!(picked[..], [IfKind::Addr(ip)] if ip == one));

            assert!(interfaces(&[IpAddr::V4(Ipv4Addr::LOCALHOST)]).is_none());
            assert!(interfaces(&[IpAddr::V6(Ipv6Addr::LOCALHOST)]).is_none());
            assert!(interfaces(&[]).is_none());
        }

        #[test]
        fn loopback_interfaces_are_found_by_name() {
            // Every machine CI runs on has one.
            assert!(!loopback_interfaces().is_empty());
        }

        #[test]
        fn host_name_comes_from_the_pin() {
            let mut pin = [0u8; 32];
            pin[..4].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
            assert_eq!(host_name(&pin), "spiral-deadbeef.local.");
        }

        #[test]
        fn loopback_only_is_refused_before_any_socket() {
            let config = AdvertiseConfig {
                name: "Test".into(),
                port: 47474,
                spki_sha256: [1; 32],
                listen: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            };
            assert!(matches!(
                Advertiser::start(&config),
                Err(AdvertiseError::LoopbackOnly)
            ));
        }
    }
}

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
}
