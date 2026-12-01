//! Finding a host on the LAN over Bonjour (mDNS/DNS-SD).
//!
//! A host advertises [`SERVICE_TYPE`] with its display name as the instance
//! name and two TXT records:
//!
//! ```text
//! v=1
//! ph=<pin hint>
//! ```
//!
//! - `v`: [`DISCOVERY_VERSION`].
//! - `ph`: the [`pin_hint`], the first [`PIN_HINT_BYTES`] bytes of the host
//!   key's SPKI SHA-256 (the invite's `pin`), unpadded base64url.
//!
//! Discovery is only a hint. Anyone on the LAN can answer for any name with
//! any TXT records, so an advertisement only tells a paired client where its
//! host might be now, after a DHCP change. The pin hint lets the client pick
//! its own host out of several before it connects. Trust still comes from the
//! TLS handshake alone: the client accepts the connection only if the host's
//! key matches the full pin it saved when it paired.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;

/// The DNS-SD service type, without the domain.
pub const SERVICE_TYPE: &str = "_spiral._tcp";

/// What the `v` TXT record carries.
pub const DISCOVERY_VERSION: u32 = 1;

/// The TXT key for [`DISCOVERY_VERSION`].
pub const TXT_VERSION: &str = "v";

/// The TXT key for the [`pin_hint`].
pub const TXT_PIN_HINT: &str = "ph";

/// How many bytes of the pin the hint keeps: enough to tell a few hosts
/// apart, far too few to stand in for the pin.
pub const PIN_HINT_BYTES: usize = 8;

/// The pin hint for a host key's SPKI SHA-256: its first [`PIN_HINT_BYTES`]
/// bytes, unpadded base64url (11 characters).
pub fn pin_hint(spki_sha256: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(&spki_sha256[..PIN_HINT_BYTES])
}

/// Whether an advertised pin hint could belong to the host with this pin.
/// A match only says the advertisement is worth trying; the TLS handshake
/// checks the full pin.
pub fn pin_hint_matches(hint: &str, spki_sha256: &[u8; 32]) -> bool {
    hint == pin_hint(spki_sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_is_the_first_eight_bytes_as_base64url() {
        let mut pin = [0u8; 32];
        for (i, byte) in pin.iter_mut().enumerate() {
            *byte = 0xf0u8.wrapping_add(i as u8);
        }
        let hint = pin_hint(&pin);
        assert_eq!(hint.len(), 11);
        assert_eq!(hint, "8PHy8_T19vc");
        assert_eq!(
            URL_SAFE_NO_PAD.decode(&hint).unwrap(),
            &pin[..PIN_HINT_BYTES]
        );
        assert!(hint
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    }

    #[test]
    fn hint_ignores_the_rest_of_the_pin() {
        let a = [7u8; 32];
        let mut b = a;
        b[PIN_HINT_BYTES] ^= 1;
        assert_eq!(pin_hint(&a), pin_hint(&b));
        let mut c = a;
        c[PIN_HINT_BYTES - 1] ^= 1;
        assert_ne!(pin_hint(&a), pin_hint(&c));
    }

    #[test]
    fn matches_only_its_own_hint() {
        let pin = [42u8; 32];
        assert!(pin_hint_matches(&pin_hint(&pin), &pin));
        assert!(!pin_hint_matches(&pin_hint(&[43u8; 32]), &pin));
        assert!(!pin_hint_matches("", &pin));
    }
}
