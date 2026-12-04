//! The Bonjour advertiser against the system's mDNS responder.
#![cfg(feature = "bonjour")]

use spiral_host_api::advertise::ADVERTISE_STOP_TIMEOUT;
use spiral_host_api::{AdvertiseConfig, AdvertiseError, Advertiser};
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

/// Starts, or `None` where there is nothing to advertise on (a runner with
/// no LAN interface) or no system responder to use (Linux).
fn start(config: &AdvertiseConfig) -> Option<Advertiser> {
    match Advertiser::start(config) {
        Ok(advertiser) => Some(advertiser),
        Err(AdvertiseError::NoLanInterface) => {
            eprintln!("no LAN interface here: skipping");
            None
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(AdvertiseError::Unsupported) => None,
        Err(e) => panic!("advertising failed: {e}"),
    }
}

#[test]
fn stop_unregisters_within_its_bound() {
    let Some(advertiser) = start(&config(&unique_name("stop"), [3; 32])) else {
        return;
    };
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
    let Some(advertiser) = start(&config(&unique_name("drop"), [4; 32])) else {
        return;
    };
    let started = Instant::now();
    drop(advertiser);
    assert!(started.elapsed() < Duration::from_millis(100));
}

/// Looks the service up with `dns-sd -L`: found with its port and TXT
/// records, then gone once stopped. Ignored by default: it needs a LAN
/// interface. Run it with
/// `cargo test -p spiral-host-api --features bonjour -- --ignored`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a LAN interface"]
fn dns_sd_sees_it_come_and_go() {
    use spiral_sync::discovery::pin_hint;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;

    let name = unique_name("browse");
    let pin = [9u8; 32];
    let advertiser = start(&config(&name, pin)).expect("advertising started");

    // `dns-sd -L` resolves the instance and keeps printing changes.
    let mut lookup = Command::new("dns-sd")
        .args(["-L", &name, "_spiral._tcp", "local"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (lines, received) = mpsc::channel();
    let stdout = lookup.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let found = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = received.recv_timeout(left).expect("not resolved in time");
        if line.contains("can be reached at") {
            // The TXT record follows on the next line.
            let txt = received.recv_timeout(Duration::from_secs(2)).unwrap();
            break format!("{line}\n{txt}");
        }
    };
    let _ = lookup.kill();
    let _ = lookup.wait();
    assert!(found.contains(":47474"), "{found}");
    assert!(found.contains("v=1"), "{found}");
    assert!(found.contains(&format!("ph={}", pin_hint(&pin))), "{found}");

    advertiser.stop();
    // Gone: a browse may still replay it from the responder's cache, but its
    // last word on it is a removal.
    let mut browse = Command::new("dns-sd")
        .args(["-B", "_spiral._tcp", "local"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let _ = browse.kill();
    let output = browse.wait_with_output().unwrap();
    let listed = String::from_utf8_lossy(&output.stdout);
    let last = listed.lines().rfind(|l| l.contains(&name));
    assert!(last.is_none_or(|l| l.contains(" Rmv ")), "{listed}");
}
