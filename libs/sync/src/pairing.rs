//! Pairing a client with a host: the invite a QR code carries, and the
//! request and response of the host's pairing endpoint.
//!
//! The host shows a [`PairingInvite`] as a QR code while its pairing window
//! is open. The client connects to one of its addresses, trusts the host only
//! if the TLS key matches the invite's pin, and sends a [`PairRequest`] with
//! the invite's secret. Once the user approves on the host, the client gets a
//! [`PairResponse`] holding its own device id and bearer token.

use crate::ids::LibraryId;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// The pairing protocol version an invite carries as `v`.
pub const PAIRING_VERSION: u32 = 1;

/// What every invite URI starts with.
pub const INVITE_URI_PREFIX: &str = "spiral://pair?";

/// The most addresses one invite may list, so a QR code stays scannable.
pub const MAX_INVITE_HOSTS: usize = 8;

/// The longest device name a host keeps, in characters.
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

/// The one-time secret a pairing window accepts: 256 random bits. It reads
/// and writes as unpadded base64url, and its `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingSecret([u8; 32]);

impl PairingSecret {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        PairingSecret(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Unpadded base64url: 43 characters.
    pub fn to_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Reads unpadded base64url. Anything that isn't exactly 32 bytes in
    /// canonical form is `None`.
    pub fn from_base64url(text: &str) -> Option<Self> {
        decode_32(text).map(PairingSecret)
    }
}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingSecret(..)")
    }
}

impl Serialize for PairingSecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_base64url())
    }
}

impl<'de> Deserialize<'de> for PairingSecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        PairingSecret::from_base64url(&text).ok_or_else(|| {
            serde::de::Error::custom("a pairing secret is 32 bytes of unpadded base64url")
        })
    }
}

fn decode_32(text: &str) -> Option<[u8; 32]> {
    // 32 bytes are 43 characters; checking first bounds the decode.
    if text.len() != 43 {
        return None;
    }
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

/// What a pairing QR code carries: where the host is, the key it must
/// present, and the secret that lets one device pair.
///
/// As text it is a URI ([`to_uri`](Self::to_uri), [`parse`](Self::parse)):
///
/// ```text
/// spiral://pair?v=1&host=192.168.1.20&host=fd00::20&port=7878&pin=<base64url>&secret=<base64url>
/// ```
///
/// - `v`: the protocol version, [`PAIRING_VERSION`].
/// - `host`: an IP address to try, once per address, in order. 1 to
///   [`MAX_INVITE_HOSTS`]. IPv6 is written bare, without brackets.
/// - `port`: the TCP port, 1 to 65535.
/// - `pin`: SHA-256 of the host key's SubjectPublicKeyInfo, unpadded
///   base64url. The client accepts a TLS connection only from that key.
/// - `secret`: the [`PairingSecret`], unpadded base64url.
///
/// Every value is plain ASCII that needs no percent-encoding. Unknown keys
/// are ignored, so a later version 1 host may add some.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingInvite {
    pub hosts: Vec<IpAddr>,
    pub port: u16,
    pub spki_sha256: [u8; 32],
    pub secret: PairingSecret,
}

impl fmt::Debug for PairingInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingInvite")
            .field("hosts", &self.hosts)
            .field("port", &self.port)
            .field("spki_sha256", &URL_SAFE_NO_PAD.encode(self.spki_sha256))
            .finish_non_exhaustive()
    }
}

/// Why text isn't a pairing invite. Never quotes the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteError {
    /// It doesn't start with [`INVITE_URI_PREFIX`].
    NotAnInvite,
    /// The `v` it carries isn't one this build speaks. The host is newer.
    UnsupportedVersion,
    /// A required key is absent.
    Missing(&'static str),
    /// A key that takes one value appears twice.
    Duplicate(&'static str),
    /// A value is malformed, or a part isn't `key=value`.
    Invalid(&'static str),
    /// More than [`MAX_INVITE_HOSTS`] addresses.
    TooManyHosts,
}

impl fmt::Display for InviteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InviteError::NotAnInvite => write!(f, "not a Spiral pairing code"),
            InviteError::UnsupportedVersion => {
                write!(f, "this pairing code needs a newer version of Spiral")
            }
            InviteError::Missing(key) => write!(f, "pairing code has no {key}"),
            InviteError::Duplicate(key) => write!(f, "pairing code has more than one {key}"),
            InviteError::Invalid(key) => write!(f, "pairing code has a malformed {key}"),
            InviteError::TooManyHosts => write!(
                f,
                "pairing code lists more than {MAX_INVITE_HOSTS} addresses"
            ),
        }
    }
}

impl std::error::Error for InviteError {}

impl PairingInvite {
    /// The invite as a `spiral://pair?...` URI, for a QR code.
    pub fn to_uri(&self) -> String {
        let mut uri = format!("{INVITE_URI_PREFIX}v={PAIRING_VERSION}");
        for host in &self.hosts {
            uri.push_str(&format!("&host={host}"));
        }
        uri.push_str(&format!(
            "&port={}&pin={}&secret={}",
            self.port,
            URL_SAFE_NO_PAD.encode(self.spki_sha256),
            self.secret.to_base64url()
        ));
        uri
    }

    /// Reads an invite URI. Rejects other schemes, a version other than
    /// [`PAIRING_VERSION`], and any missing, repeated or malformed field.
    pub fn parse(uri: &str) -> Result<Self, InviteError> {
        let (scheme, rest) = uri.split_once("://").ok_or(InviteError::NotAnInvite)?;
        if !scheme.eq_ignore_ascii_case("spiral") {
            return Err(InviteError::NotAnInvite);
        }
        let query = rest.strip_prefix("pair?").ok_or(InviteError::NotAnInvite)?;

        let mut version = None;
        let mut hosts = Vec::new();
        let mut port = None;
        let mut pin = None;
        let mut secret = None;
        for part in query.split('&') {
            let (key, value) = part.split_once('=').ok_or(InviteError::Invalid("part"))?;
            match key {
                "v" => set_once(&mut version, "v", value)?,
                "host" => hosts.push(value),
                "port" => set_once(&mut port, "port", value)?,
                "pin" => set_once(&mut pin, "pin", value)?,
                "secret" => set_once(&mut secret, "secret", value)?,
                _ => {}
            }
        }

        // The version first: a newer host may have changed everything else.
        match version {
            None => return Err(InviteError::Missing("v")),
            Some(v) if v == PAIRING_VERSION.to_string() => {}
            Some(v) if is_decimal(v) => return Err(InviteError::UnsupportedVersion),
            Some(_) => return Err(InviteError::Invalid("v")),
        }
        if hosts.is_empty() {
            return Err(InviteError::Missing("host"));
        }
        if hosts.len() > MAX_INVITE_HOSTS {
            return Err(InviteError::TooManyHosts);
        }
        let hosts = hosts
            .into_iter()
            .map(|host| {
                IpAddr::from_str(host)
                    .ok()
                    .filter(|ip| !ip.is_unspecified() && !ip.is_multicast())
                    .ok_or(InviteError::Invalid("host"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let port = port.ok_or(InviteError::Missing("port"))?;
        let port = is_decimal(port)
            .then(|| port.parse::<u16>().ok())
            .flatten()
            .filter(|&port| port != 0)
            .ok_or(InviteError::Invalid("port"))?;
        let pin = pin.ok_or(InviteError::Missing("pin"))?;
        let spki_sha256 = decode_32(pin).ok_or(InviteError::Invalid("pin"))?;
        let secret = secret.ok_or(InviteError::Missing("secret"))?;
        let secret = PairingSecret::from_base64url(secret).ok_or(InviteError::Invalid("secret"))?;
        Ok(PairingInvite {
            hosts,
            port,
            spki_sha256,
            secret,
        })
    }
}

fn set_once<'a>(
    slot: &mut Option<&'a str>,
    key: &'static str,
    value: &'a str,
) -> Result<(), InviteError> {
    if slot.replace(value).is_some() {
        return Err(InviteError::Duplicate(key));
    }
    Ok(())
}

fn is_decimal(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The body of `POST /v1/pair`: the invite's secret and the name the host
/// shows for this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRequest {
    pub secret: PairingSecret,
    /// Shown on the host ("Pair <name>?") and in its device list. The host
    /// cleans it with [`clean_device_name`].
    pub device_name: String,
}

/// What a client keeps once paired. The token goes in the Keychain (or
/// the platform's equivalent) and is sent as `Authorization: Bearer`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResponse {
    /// This device's id on the host.
    pub device_id: String,
    /// This device's bearer token. The host keeps only its hash, so it
    /// can't be shown again: a lost token means pairing again.
    pub token: String,
    /// The library the host serves, as `/v1/sync/state` reports it.
    pub library_id: LibraryId,
    /// The name the host goes by, such as the computer's name, for the
    /// client to show.
    pub host_name: String,
}

impl fmt::Debug for PairResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairResponse")
            .field("device_id", &self.device_id)
            .field("library_id", &self.library_id)
            .field("host_name", &self.host_name)
            .finish_non_exhaustive()
    }
}

/// A device name as a host keeps it: control characters dropped,
/// surrounding whitespace trimmed, at most [`MAX_DEVICE_NAME_CHARS`]
/// characters. `None` when nothing is left.
pub fn clean_device_name(name: &str) -> Option<String> {
    let kept: String = name.chars().filter(|c| !c.is_control()).collect();
    let cleaned: String = kept.trim().chars().take(MAX_DEVICE_NAME_CHARS).collect();
    // Cutting can leave whitespace at the end.
    let cleaned = cleaned.trim_end();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite() -> PairingInvite {
        PairingInvite {
            hosts: vec!["192.168.1.20".parse().unwrap(), "fd00::20".parse().unwrap()],
            port: 7878,
            spki_sha256: [7; 32],
            secret: PairingSecret::from_bytes([9; 32]),
        }
    }

    #[test]
    fn an_invite_round_trips() {
        let uri = invite().to_uri();
        assert_eq!(
            uri,
            format!(
                "spiral://pair?v=1&host=192.168.1.20&host=fd00::20&port=7878&pin={}&secret={}",
                URL_SAFE_NO_PAD.encode([7; 32]),
                URL_SAFE_NO_PAD.encode([9; 32])
            )
        );
        assert_eq!(PairingInvite::parse(&uri).unwrap(), invite());
    }

    #[test]
    fn unknown_keys_and_order_dont_matter() {
        let pin = URL_SAFE_NO_PAD.encode([7; 32]);
        let secret = URL_SAFE_NO_PAD.encode([9; 32]);
        let uri = format!(
            "SPIRAL://pair?secret={secret}&name=Mac&port=7878&host=192.168.1.20\
             &pin={pin}&host=fd00::20&v=1"
        );
        assert_eq!(PairingInvite::parse(&uri).unwrap(), invite());
    }

    #[test]
    fn malformed_invites_are_rejected() {
        let good = invite().to_uri();
        let pin = URL_SAFE_NO_PAD.encode([7; 32]);
        let secret = URL_SAFE_NO_PAD.encode([9; 32]);
        let with = |from: &str, to: &str| good.replacen(from, to, 1);
        let cases: Vec<(String, InviteError)> = vec![
            ("".into(), InviteError::NotAnInvite),
            ("https://pair?v=1".into(), InviteError::NotAnInvite),
            (with("pair?", "pairing?"), InviteError::NotAnInvite),
            (with("v=1", "v=2"), InviteError::UnsupportedVersion),
            (with("v=1", "v=x"), InviteError::Invalid("v")),
            (with("v=1&", ""), InviteError::Missing("v")),
            (format!("{good}&v=1"), InviteError::Duplicate("v")),
            (format!("{good}&port=1"), InviteError::Duplicate("port")),
            (format!("{good}&pin={pin}"), InviteError::Duplicate("pin")),
            (
                format!("{good}&secret={secret}"),
                InviteError::Duplicate("secret"),
            ),
            (format!("{good}&junk"), InviteError::Invalid("part")),
            (
                with("&host=192.168.1.20&host=fd00::20", ""),
                InviteError::Missing("host"),
            ),
            (
                with("192.168.1.20", "nas.local"),
                InviteError::Invalid("host"),
            ),
            (
                with("192.168.1.20", "0.0.0.0"),
                InviteError::Invalid("host"),
            ),
            (
                with("192.168.1.20", "224.0.0.1"),
                InviteError::Invalid("host"),
            ),
            (with("fd00::20", "[fd00::20]"), InviteError::Invalid("host")),
            (
                with("fd00::20", "fe80::1%25en0"),
                InviteError::Invalid("host"),
            ),
            (with("port=7878&", ""), InviteError::Missing("port")),
            (with("7878", "0"), InviteError::Invalid("port")),
            (with("7878", "65536"), InviteError::Invalid("port")),
            (with("7878", "+7878"), InviteError::Invalid("port")),
            (
                with(&format!("&pin={pin}"), ""),
                InviteError::Missing("pin"),
            ),
            (with(&pin, &pin[..42]), InviteError::Invalid("pin")),
            (with(&pin, &format!("{pin}=")), InviteError::Invalid("pin")),
            (
                with(&pin, &URL_SAFE_NO_PAD.encode([7; 33])),
                InviteError::Invalid("pin"),
            ),
            (
                with(&format!("&secret={secret}"), ""),
                InviteError::Missing("secret"),
            ),
            (
                with(&secret, &secret.replace('J', "+")),
                InviteError::Invalid("secret"),
            ),
            (format!("{good}#frag"), InviteError::Invalid("secret")),
        ];
        for (uri, expected) in cases {
            assert_eq!(PairingInvite::parse(&uri), Err(expected.clone()), "{uri}");
        }

        let many_hosts = (1..=9)
            .map(|i| format!("&host=10.0.0.{i}"))
            .collect::<String>();
        let too_many = with("&host=192.168.1.20&host=fd00::20", &many_hosts);
        assert_eq!(
            PairingInvite::parse(&too_many),
            Err(InviteError::TooManyHosts)
        );
    }

    #[test]
    fn the_secret_never_shows_in_debug_output_or_errors() {
        let secret = URL_SAFE_NO_PAD.encode([9; 32]);
        assert!(!format!("{:?}", invite()).contains(&secret));
        assert!(!format!("{:?}", invite().secret).contains(&secret));
        let bad = invite().to_uri().replace("port=7878", "port=x");
        let err = PairingInvite::parse(&bad).unwrap_err().to_string();
        assert!(!err.contains(&secret), "{err}");
    }

    #[test]
    fn a_non_canonical_secret_is_refused() {
        let good = URL_SAFE_NO_PAD.encode([0xff; 32]);
        assert!(PairingSecret::from_base64url(&good).is_some());
        // The last character carries 2 spare bits; setting them is not
        // the canonical encoding of any 32 bytes.
        let mut bad = good.clone();
        bad.pop();
        bad.push('9');
        assert!(PairingSecret::from_base64url(&bad).is_none());
    }

    #[test]
    fn device_names_are_cleaned() {
        assert_eq!(
            clean_device_name("  Bryan's iPhone \n"),
            Some("Bryan's iPhone".into())
        );
        assert_eq!(
            clean_device_name("a\u{7}b\u{1b}[31mc"),
            Some("ab[31mc".into())
        );
        assert_eq!(clean_device_name(" \t\r\n"), None);
        assert_eq!(clean_device_name(""), None);
        let long = "é".repeat(100);
        assert_eq!(
            clean_device_name(&long).unwrap().chars().count(),
            MAX_DEVICE_NAME_CHARS
        );
        // A cut that lands after a space doesn't leave it dangling.
        let spaced = format!("{} b", "a".repeat(MAX_DEVICE_NAME_CHARS - 1));
        assert_eq!(
            clean_device_name(&spaced).unwrap(),
            "a".repeat(MAX_DEVICE_NAME_CHARS - 1)
        );
    }
}
