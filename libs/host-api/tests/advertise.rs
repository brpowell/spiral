//! The Bonjour advertiser against a real mDNS responder on this machine.
#![cfg(feature = "bonjour")]

use mdns_sd::{ServiceDaemon, ServiceEvent};
use spiral_host_api::advertise::ADVERTISE_STOP_TIMEOUT;
use spiral_host_api::{AdvertiseConfig, Advertiser};
use spiral_sync::discovery::{pin_hint, SERVICE_TYPE};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

fn config(name: &str, pin: [u8; 32]) -> AdvertiseConfig {
    AdvertiseConfig {
        name: name.into(),
        port: 47474,
        spki_sha256: pin,
        listen: vec![
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ],
    }
}

/// A name no other run on the LAN uses at the same time.
fn unique_name(label: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    format!(
        "spiral-test-{label}-{:08x}",
        RandomState::new().hash_one(0) as u32
    )
}

#[test]
fn stop_unregisters_within_its_bound() {
    let advertiser = Advertiser::start(&config(&unique_name("stop"), [3; 32])).unwrap();
    assert!(advertiser.fullname().ends_with("._spiral._tcp.local."));
    let started = Instant::now();
    advertiser.stop();
    let took = started.elapsed();
    assert!(
        took <= ADVERTISE_STOP_TIMEOUT + Duration::from_millis(100),
        "stop took {took:?}"
    );
}

#[test]
fn drop_without_stop_does_not_block() {
    let advertiser = Advertiser::start(&config(&unique_name("drop"), [4; 32])).unwrap();
    let started = Instant::now();
    drop(advertiser);
    assert!(started.elapsed() < Duration::from_millis(100));
}

/// Browses for the service from a second responder on this machine: found
/// with its TXT records, then removed on stop. Ignored by default: it needs a
/// network interface with multicast, which CI runners may not have. Run it
/// with `cargo test -p spiral-host-api --features bonjour -- --ignored`.
#[test]
#[ignore = "needs a LAN interface with multicast"]
fn a_browser_sees_it_come_and_go() {
    let name = unique_name("browse");
    let pin = [9u8; 32];
    let browser = ServiceDaemon::new().unwrap();
    let events = browser.browse(&format!("{SERVICE_TYPE}.local.")).unwrap();
    let advertiser = Advertiser::start(&config(&name, pin)).unwrap();
    let fullname = advertiser.fullname().to_string();

    let deadline = Instant::now() + Duration::from_secs(10);
    let resolved = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events
            .recv_timeout(left)
            .expect("service not resolved in time")
        {
            ServiceEvent::ServiceResolved(service) if service.get_fullname() == fullname => {
                break service
            }
            _ => {}
        }
    };
    assert_eq!(resolved.get_port(), 47474);
    assert_eq!(resolved.get_property_val_str("v"), Some("1"));
    assert_eq!(
        resolved.get_property_val_str("ph"),
        Some(pin_hint(&pin).as_str())
    );
    assert_eq!(resolved.get_properties().len(), 2);
    assert!(resolved
        .get_addresses()
        .iter()
        .all(|ip| !ip.to_ip_addr().is_loopback()));

    advertiser.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left).expect("no goodbye seen in time") {
            ServiceEvent::ServiceRemoved(_, removed) if removed == fullname => break,
            _ => {}
        }
    }
    let _ = browser.shutdown();
}
