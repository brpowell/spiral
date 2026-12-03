use super::*;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

fn bridge() -> (ConfirmBridge, Arc<Mutex<Vec<PairingRequestEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let bridge = ConfirmBridge::new(Duration::from_secs(60), move |event| {
        sink.lock().unwrap().push(event)
    });
    (bridge, events)
}

fn asked_id(events: &Mutex<Vec<PairingRequestEvent>>) -> u64 {
    match events.lock().unwrap().last() {
        Some(PairingRequestEvent::Ask { id, .. }) => *id,
        other => panic!("expected a question, got {other:?}"),
    }
}

fn poll_once<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test]
async fn an_approval_resolves_the_question_it_was_for() {
    let (bridge, events) = bridge();
    let confirm = bridge.confirm("Bryan's iPhone", "1234", Some("iPhone"));
    let id = asked_id(&events);
    assert_eq!(
        events.lock().unwrap()[0],
        PairingRequestEvent::Ask {
            id,
            name: "Bryan's iPhone".into(),
            code: "1234".into(),
            replaces: Some("iPhone".into()),
            expires_in_ms: 60_000,
        }
    );
    assert!(bridge.answer(id, true));
    assert!(confirm.await);
    // Answered, so no dismissal follows.
    assert_eq!(events.lock().unwrap().len(), 1);
    // A second answer to the same question does nothing.
    assert!(!bridge.answer(id, false));
}

#[tokio::test]
async fn a_decline_resolves_false() {
    let (bridge, events) = bridge();
    let confirm = bridge.confirm("Phone", "1234", None);
    assert!(bridge.answer(asked_id(&events), false));
    assert!(!confirm.await);
}

#[test]
fn a_stale_or_unknown_id_does_nothing() {
    let (bridge, events) = bridge();
    let first = bridge.confirm("Phone", "1234", None);
    let first_id = asked_id(&events);
    drop(first);
    let second = bridge.confirm("Tablet", "1234", None);
    let second_id = asked_id(&events);
    assert_ne!(first_id, second_id);

    // The earlier question's id, and one never asked, are ignored.
    assert!(!bridge.answer(first_id, true));
    assert!(!bridge.answer(second_id + 100, true));
    let mut second = pin!(second);
    assert_eq!(poll_once(second.as_mut()), Poll::Pending);
    // The waiting question still takes its own answer.
    assert!(bridge.answer(second_id, false));
    assert_eq!(poll_once(second.as_mut()), Poll::Ready(false));
}

#[test]
fn a_dropped_future_dismisses_the_prompt() {
    let (bridge, events) = bridge();
    let confirm = bridge.confirm("Phone", "1234", None);
    let id = asked_id(&events);
    // The host timed out, or the device went away.
    drop(confirm);
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&PairingRequestEvent::Dismiss { id })
    );
    // An answer that arrives after that does nothing.
    assert!(!bridge.answer(id, true));
}

#[tokio::test]
async fn a_timeout_dismisses_the_prompt() {
    let (bridge, events) = bridge();
    // As the host waits: no answer within the timeout drops the future.
    let answered = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        bridge.confirm("Phone", "1234", None),
    )
    .await;
    assert!(answered.is_err());
    let id = match &events.lock().unwrap()[..] {
        [PairingRequestEvent::Ask { id, .. }, PairingRequestEvent::Dismiss { id: dismissed }] => {
            assert_eq!(id, dismissed);
            *id
        }
        other => panic!("{other:?}"),
    };
    assert!(!bridge.answer(id, true));
}

#[test]
fn request_events_serialize_with_their_kind() {
    assert_eq!(
        serde_json::to_value(PairingRequestEvent::Ask {
            id: 7,
            name: "Phone".into(),
            code: "0472".into(),
            replaces: Some("iPhone".into()),
            expires_in_ms: 60_000,
        })
        .unwrap(),
        serde_json::json!({
            "kind": "ask",
            "id": 7,
            "name": "Phone",
            "code": "0472",
            "replaces": "iPhone",
            "expiresInMs": 60_000,
        })
    );
    assert_eq!(
        serde_json::to_value(PairingRequestEvent::Dismiss { id: 7 }).unwrap(),
        serde_json::json!({ "kind": "dismiss", "id": 7 })
    );
}

fn running(addresses: &[&str]) -> HostStatus {
    HostStatus {
        enabled: true,
        running: true,
        port: Some(47474),
        addresses: addresses.iter().map(|a| a.to_string()).collect(),
        error: None,
    }
}

fn secret() -> PairingSecret {
    PairingSecret::from_bytes([7; 32])
}

#[test]
fn the_invite_lists_lan_addresses_only_and_at_most_the_cap() {
    let mut addresses = vec!["127.0.0.1", "::1", "fe80::1", "169.254.0.9", "not an ip"];
    let lan: Vec<String> = (1..=10).map(|i| format!("192.168.1.{i}")).collect();
    addresses.extend(lan.iter().map(String::as_str));
    addresses.push("fd00::20");

    let invite = build_invite(&running(&addresses), [3; 32], None, secret()).unwrap();
    assert_eq!(invite.hosts.len(), MAX_INVITE_HOSTS);
    let expected: Vec<IpAddr> = lan[..MAX_INVITE_HOSTS]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
    assert_eq!(invite.hosts, expected);
    assert_eq!(invite.port, 47474);
    assert_eq!(invite.spki_sha256, [3; 32]);
    assert_eq!(invite.secret, secret());

    // It round-trips through the QR text, as a device reads it.
    let parsed = PairingInvite::parse(&invite.to_uri()).unwrap();
    assert_eq!(parsed, invite);
}

#[test]
fn the_invite_keeps_ipv6_lan_addresses() {
    let invite = build_invite(
        &running(&["fe80::1%en0", "fd00::20"]),
        [0; 32],
        None,
        secret(),
    )
    .unwrap();
    assert_eq!(invite.hosts, vec!["fd00::20".parse::<IpAddr>().unwrap()]);
}

#[test]
fn no_invite_without_a_running_host_or_an_address() {
    let stopped = HostStatus {
        running: false,
        ..running(&["192.168.1.2"])
    };
    assert_eq!(
        build_invite(&stopped, [0; 32], None, secret()).err(),
        Some(HostError::NotRunning)
    );
    assert_eq!(
        build_invite(&running(&["127.0.0.1", "fe80::1"]), [0; 32], None, secret()).err(),
        Some(HostError::NoAddresses)
    );
}

#[test]
fn the_invite_carries_the_local_name_hint() {
    let status = running(&["192.168.1.20"]);
    let local = Some("Studio-Mac.local".to_string());
    let invite = build_invite(&status, [3; 32], local, secret()).unwrap();
    assert_eq!(invite.local_name.as_deref(), Some("Studio-Mac.local"));
    assert!(invite.to_uri().contains("mdns=Studio-Mac.local"));
}

#[test]
fn the_qr_matrix_is_square_and_holds_the_text() {
    let uri = build_invite(
        &running(&["192.168.1.20", "fd00::20"]),
        [9; 32],
        None,
        secret(),
    )
    .unwrap()
    .to_uri();
    let qr = qr_matrix(&uri).unwrap();
    assert_eq!(qr.modules.len(), qr.size * qr.size);
    // Versions run 21 to 177 modules a side, in steps of 4.
    assert!((21..=177).contains(&qr.size) && (qr.size - 21).is_multiple_of(4));
    // The top-left finder pattern: a dark 7-module border.
    assert!((0..7).all(|i| qr.modules[i] && qr.modules[i * qr.size]));
}

/// The invite with the most a host lists: every address slot, IPv6, and the
/// longest `mdns` hint.
fn longest_invite_uri() -> String {
    let hosts: Vec<String> = (0..spiral_sync::MAX_INVITE_HOSTS)
        .map(|i| format!("fd00:1234:5678:9abc:def0:1234:5678:{i:x}"))
        .collect();
    let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
    let local = Some(format!("{}.local", "a".repeat(63)));
    build_invite(&running(&hosts), [9; 32], local, secret())
        .unwrap()
        .to_uri()
}

#[test]
fn the_brandmark_square_is_centred_and_small() {
    for size in (21..=177).step_by(4) {
        let logo = logo_region(size);
        assert_eq!(logo.x, logo.y);
        assert_eq!(logo.x * 2 + logo.size, size, "centred at {size}");
        // Never wider than a quarter of the side: about 6% of the code.
        assert!(logo.size * 4 <= size, "{size}: {logo:?}");
    }
}

#[test]
fn the_code_still_reads_with_the_brandmark_over_its_middle() {
    let short = build_invite(&running(&["192.168.1.20"]), [9; 32], None, secret())
        .unwrap()
        .to_uri();
    for uri in [short, longest_invite_uri()] {
        let qr = qr_matrix(&uri).unwrap();
        // Draw it as the app does: light under the logo, with the app's
        // 2-module quiet zone (`QUIET` in HostQrCode.tsx), a few pixels per
        // module.
        let (quiet, scale) = (2, 4);
        let side = (qr.size + quiet * 2) * scale;
        let logo = qr.logo;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let (mx, my) = (x / scale, y / scale);
            if mx < quiet || my < quiet || mx >= qr.size + quiet || my >= qr.size + quiet {
                return 255;
            }
            let (mx, my) = (mx - quiet, my - quiet);
            let covered = (logo.x..logo.x + logo.size).contains(&mx)
                && (logo.y..logo.y + logo.size).contains(&my);
            if !covered && qr.modules[my * qr.size + mx] {
                0
            } else {
                255
            }
        });
        let grids = image.detect_grids();
        assert_eq!(grids.len(), 1, "{uri}");
        let (_, text) = grids[0].decode().unwrap();
        assert_eq!(text, uri);
    }
}

#[test]
fn window_events_carry_state_and_reason_only() {
    let event = PairingWindowEvent::from(WindowState {
        generation: 4,
        status: WindowStatus::Closed,
        close_reason: Some(CloseReason::TooManyWrongSecrets),
        device_id: None,
    });
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "generation": 4, "state": "closed", "reason": "tooManyWrongCodes", "deviceId": null
        })
    );
    let event = PairingWindowEvent::from(WindowState {
        generation: 5,
        status: WindowStatus::Confirming,
        close_reason: None,
        device_id: None,
    });
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "generation": 5, "state": "confirming", "reason": null, "deviceId": null
        })
    );
    // A reconnect names the device, so the dialog can say which.
    let event = PairingWindowEvent::from(WindowState {
        generation: 6,
        status: WindowStatus::Closed,
        close_reason: Some(CloseReason::Reconnected),
        device_id: Some("dev-1".into()),
    });
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "generation": 6, "state": "closed", "reason": "reconnected", "deviceId": "dev-1"
        })
    );
}
