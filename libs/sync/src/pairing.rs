//! Pairing a client with a host: the invite a QR code carries, and the
//! request and response of the host's pairing endpoint.
//!
//! The host shows a [`PairingInvite`] as a QR code while its pairing window
//! is open. The client connects to one of its addresses, trusts the host only
//! if the TLS key matches the invite's pin, and claims the invite with a
//! [`PairRequest`] holding its secret. The host answers at once with a
//! [`PairClaimResponse`]: its own nonce for the check code and an attempt id.
//! The client then waits with a [`PairWaitRequest`], and once the user
//! approves on the host it gets a [`PairResponse`] holding its own device id
//! and bearer token.
//!
//! A paired client that lost its host (the host's addresses changed) scans
//! a fresh invite from it, and [`PairingInvite::addresses_for`] gives it
//! [`HostAddresses`] to try if the pin is the one it saved. It saves them
//! only once it has reached its host there, and never pairs again.

use crate::customization::Capabilities;
use crate::ids::LibraryId;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use unicode_general_category::{get_general_category, GeneralCategory};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// The pairing protocol version an invite carries as `v`.
pub const PAIRING_VERSION: u32 = 1;

/// What every invite URI starts with.
pub const INVITE_URI_PREFIX: &str = "spiral://pair?";

/// The most addresses one invite may list, so a QR code stays scannable.
pub const MAX_INVITE_HOSTS: usize = 8;

/// The longest device name a host keeps, in user-perceived characters
/// (extended grapheme clusters): "é" written with a combining accent, a
/// flag, or an emoji with a skin tone each count once, as do wide CJK
/// characters.
pub const MAX_DEVICE_NAME_GRAPHEMES: usize = 64;

/// The longest device name a host keeps, in bytes of UTF-8, whatever it
/// counts as in graphemes. Some clusters have no length limit of their own
/// (a run of conjoining Hangul jamo, a letter with many spacing marks), so
/// the grapheme count alone wouldn't bound what is stored and shown.
pub const MAX_DEVICE_NAME_BYTES: usize = 256;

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

/// A random value for one pairing attempt: 256 bits, unpadded base64url. The
/// device sends one with its [`PairRequest`], and the host answers with its
/// own in [`PairClaimResponse`]. Both sides turn the two, with the secret,
/// into the same [`pairing_check_code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingNonce([u8; 32]);

impl PairingNonce {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        PairingNonce(bytes)
    }

    pub fn to_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Reads unpadded base64url. Anything that isn't exactly 32 bytes in
    /// canonical form is `None`.
    pub fn from_base64url(text: &str) -> Option<Self> {
        decode_32(text).map(PairingNonce)
    }
}

impl Serialize for PairingNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_base64url())
    }
}

impl<'de> Deserialize<'de> for PairingNonce {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        PairingNonce::from_base64url(&text).ok_or_else(|| {
            serde::de::Error::custom("a pairing nonce is 32 bytes of unpadded base64url")
        })
    }
}

/// The longest [`DeviceInstallId`], in bytes.
pub const MAX_INSTALL_ID_BYTES: usize = 64;

/// An id the device makes for itself once and keeps, sent with
/// [`PairRequest`] so a host can tell the same device pairing again, such as
/// after the device removed the host while away from it. The host then
/// replaces the old pairing instead of listing the device twice.
///
/// The device owns it; the host only compares it and never reads meaning
/// into it. It proves nothing: the user still approves every pairing with
/// the check code. 1 to [`MAX_INSTALL_ID_BYTES`] bytes of letters, digits,
/// `-` and `_`, such as a UUID.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceInstallId(String);

impl DeviceInstallId {
    /// `None` unless `text` is 1 to [`MAX_INSTALL_ID_BYTES`] bytes of
    /// letters, digits, `-` and `_`.
    pub fn new(text: &str) -> Option<Self> {
        let valid = !text.is_empty()
            && text.len() <= MAX_INSTALL_ID_BYTES
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        valid.then(|| DeviceInstallId(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for DeviceInstallId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DeviceInstallId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        DeviceInstallId::new(&text).ok_or_else(|| {
            serde::de::Error::custom("a device install id is 1 to 64 letters, digits, '-' or '_'")
        })
    }
}

/// What both screens show while the host asks "Pair <name>?": 4 digits the
/// user checks are the same on the device and the host.
///
/// It is the first 4 bytes of SHA-256(`PAIRING_CHECK_CONTEXT` ‖ secret ‖
/// device nonce ‖ host nonce), big-endian, modulo 10 000, zero-padded.
///
/// - Another device that has the secret sends its own nonce, so the host
///   shows a code the user's device doesn't. It can't copy the user's
///   device nonce: that goes only to the pinned host, inside TLS.
/// - The host picks its nonce only after the device has sent its own, and
///   sends it back only to that device. So a device can't search for a
///   nonce of its own that gives the code it saw on another device's screen:
///   the code isn't known until the host has answered.
/// - The device shows the code only once it has the host's nonce for its own
///   claim. A claim lost on the way shows no code at all.
pub fn pairing_check_code(
    secret: &PairingSecret,
    device_nonce: &PairingNonce,
    host_nonce: &PairingNonce,
) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new()
        .chain_update(PAIRING_CHECK_CONTEXT)
        .chain_update(secret.as_bytes())
        .chain_update(device_nonce.0)
        .chain_update(host_nonce.0)
        .finalize();
    let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:04}", n % 10_000)
}

/// Keeps the check code's hash apart from any other use of the secret.
pub const PAIRING_CHECK_CONTEXT: &[u8] = b"spiral pairing check v2";

/// The host's id for one claim of its pairing window, from
/// [`PairClaimResponse`]: 256 random bits, unpadded base64url. The device
/// sends it back with the secret in [`PairWaitRequest`]. It is good only for
/// the window that issued it.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingAttempt([u8; 32]);

impl PairingAttempt {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        PairingAttempt(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Reads unpadded base64url. Anything that isn't exactly 32 bytes in
    /// canonical form is `None`.
    pub fn from_base64url(text: &str) -> Option<Self> {
        decode_32(text).map(PairingAttempt)
    }
}

impl fmt::Debug for PairingAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingAttempt(..)")
    }
}

impl Serialize for PairingAttempt {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_base64url())
    }
}

impl<'de> Deserialize<'de> for PairingAttempt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        PairingAttempt::from_base64url(&text).ok_or_else(|| {
            serde::de::Error::custom("a pairing attempt is 32 bytes of unpadded base64url")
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
/// spiral://pair?v=1&host=192.168.1.20&host=fd00::20&port=7878&pin=<base64url>&mdns=Studio-Mac.local&secret=<base64url>
/// ```
///
/// - `v`: the protocol version, [`PAIRING_VERSION`].
/// - `host`: an IP address to try, once per address, in order. 1 to
///   [`MAX_INVITE_HOSTS`]. IPv6 is written bare, without brackets.
/// - `port`: the TCP port, 1 to 65535.
/// - `pin`: SHA-256 of the host key's SubjectPublicKeyInfo, unpadded
///   base64url. The client accepts a TLS connection only from that key.
/// - `mdns`: optional. The host's multicast DNS name, `<label>.local` (see
///   [`local_host_name`]), for the client to resolve when every `host` has
///   gone stale. A hint like the addresses: the pin still decides.
/// - `secret`: the [`PairingSecret`], unpadded base64url.
///
/// Every value is plain ASCII that needs no percent-encoding. Unknown keys
/// are ignored, so a later version 1 host may add some. (`mdns` came that
/// way: a parser older than it skips it.)
#[derive(Clone, PartialEq, Eq)]
pub struct PairingInvite {
    pub hosts: Vec<IpAddr>,
    pub port: u16,
    pub spki_sha256: [u8; 32],
    /// The `mdns` hint, such as `Studio-Mac.local`.
    pub local_name: Option<String>,
    pub secret: PairingSecret,
}

impl fmt::Debug for PairingInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingInvite")
            .field("hosts", &self.hosts)
            .field("port", &self.port)
            .field("spki_sha256", &URL_SAFE_NO_PAD.encode(self.spki_sha256))
            .field("local_name", &self.local_name)
            .finish_non_exhaustive()
    }
}

/// Where a host is and the key it presents: an invite without its secret.
///
/// A client already paired with the host takes these from a fresh invite
/// after the host's addresses changed (another network, a new DHCP lease).
/// If the pin is the one it saved, it tries the addresses and port with its
/// saved pin and token. Only once that works (a pinned TLS handshake at
/// least, better an authenticated request) does it replace its saved
/// addresses, port and `mdns` hint; otherwise it keeps the old ones and says
/// it couldn't reach the host there. It never pairs again, so the host lists
/// no second device. A different pin is a different host: that needs a
/// normal pairing. [`PairingInvite::addresses_for`] applies the pin check.
///
/// The pin is public, so anyone can make an invite with the right pin and
/// wrong addresses. Saving before trying would let such an invite strand the
/// client; trying first leaves it where it was.
#[derive(Clone, PartialEq, Eq)]
pub struct HostAddresses {
    pub hosts: Vec<IpAddr>,
    pub port: u16,
    pub spki_sha256: [u8; 32],
    pub local_name: Option<String>,
}

impl fmt::Debug for HostAddresses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostAddresses")
            .field("hosts", &self.hosts)
            .field("port", &self.port)
            .field("spki_sha256", &URL_SAFE_NO_PAD.encode(self.spki_sha256))
            .field("local_name", &self.local_name)
            .finish()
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
            InviteError::NotAnInvite => write!(f, "not a Spiral code"),
            InviteError::UnsupportedVersion => {
                write!(f, "this code needs a newer version of Spiral")
            }
            InviteError::Missing(key) => write!(f, "code has no {key}"),
            InviteError::Duplicate(key) => write!(f, "code has more than one {key}"),
            InviteError::Invalid(key) => write!(f, "code has a malformed {key}"),
            InviteError::TooManyHosts => {
                write!(f, "code lists more than {MAX_INVITE_HOSTS} addresses")
            }
        }
    }
}

impl std::error::Error for InviteError {}

impl PairingInvite {
    /// The invite as a `spiral://pair?...` URI, for a QR code.
    pub fn to_uri(&self) -> String {
        let mut uri = address_uri(
            INVITE_URI_PREFIX,
            &self.hosts,
            self.port,
            &self.spki_sha256,
            self.local_name.as_deref(),
        );
        uri.push_str("&secret=");
        uri.push_str(&self.secret.to_base64url());
        uri
    }

    /// Reads an invite URI. Rejects other schemes, a version other than
    /// [`PAIRING_VERSION`], and any missing, repeated or malformed field.
    pub fn parse(uri: &str) -> Result<Self, InviteError> {
        let fields = Fields::read(uri, "pair?")?;
        let address = fields.address()?;
        let secret = fields.secret.ok_or(InviteError::Missing("secret"))?;
        let secret = PairingSecret::from_base64url(secret).ok_or(InviteError::Invalid("secret"))?;
        Ok(PairingInvite {
            hosts: address.hosts,
            port: address.port,
            spki_sha256: address.spki_sha256,
            local_name: address.local_name,
            secret,
        })
    }

    /// The invite's addresses, port, pin and hint, without its secret.
    pub fn addresses(&self) -> HostAddresses {
        HostAddresses {
            hosts: self.hosts.clone(),
            port: self.port,
            spki_sha256: self.spki_sha256,
            local_name: self.local_name.clone(),
        }
    }

    /// For a client already paired with the host whose key it pinned as
    /// `saved_pin`: where this invite says that host is now, if it names
    /// that host's pin. These are candidates, not facts: the pin is public,
    /// so anyone can make an invite with it. The client tries them with its
    /// saved pin and token, and replaces its saved addresses, port and hint
    /// only after a pinned TLS handshake (better, an authenticated request)
    /// succeeds at one of them. If none answers, it keeps the old ones. It
    /// doesn't call `/v1/pair`, and the secret is ignored.
    ///
    /// `None` when the pins differ: another host, which needs a normal
    /// pairing.
    pub fn addresses_for(&self, saved_pin: &[u8; 32]) -> Option<HostAddresses> {
        // The pin is public (any TLS handshake shows the key), so a plain
        // comparison leaks nothing.
        (self.spki_sha256 == *saved_pin).then(|| self.addresses())
    }
}

/// `<label>.local`, the name a host's multicast DNS responder answers to,
/// if `label` is one DNS label of letters, digits and hyphens, 1 to 63
/// long, starting and ending with a letter or digit. `None` otherwise.
pub fn local_host_name(label: &str) -> Option<String> {
    is_dns_label(label).then(|| format!("{label}{LOCAL_SUFFIX}"))
}

const LOCAL_SUFFIX: &str = ".local";

fn is_dns_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

fn is_local_name(name: &str) -> bool {
    name.len() > LOCAL_SUFFIX.len() && name.is_char_boundary(name.len() - LOCAL_SUFFIX.len()) && {
        let (label, suffix) = name.split_at(name.len() - LOCAL_SUFFIX.len());
        suffix.eq_ignore_ascii_case(LOCAL_SUFFIX) && is_dns_label(label)
    }
}

fn address_uri(
    prefix: &str,
    hosts: &[IpAddr],
    port: u16,
    spki_sha256: &[u8; 32],
    local_name: Option<&str>,
) -> String {
    let mut uri = format!("{prefix}v={PAIRING_VERSION}");
    for host in hosts {
        uri.push_str(&format!("&host={host}"));
    }
    uri.push_str(&format!(
        "&port={port}&pin={}",
        URL_SAFE_NO_PAD.encode(spki_sha256)
    ));
    if let Some(name) = local_name {
        uri.push_str(&format!("&mdns={name}"));
    }
    uri
}

/// A code's `key=value` parts, each single-value key seen at most once.
struct Fields<'a> {
    hosts: Vec<&'a str>,
    port: Option<&'a str>,
    pin: Option<&'a str>,
    mdns: Option<&'a str>,
    secret: Option<&'a str>,
}

impl<'a> Fields<'a> {
    /// Reads `spiral://<path><query>`, rejecting another scheme or path,
    /// a malformed or repeated part, and a version other than
    /// [`PAIRING_VERSION`].
    fn read(uri: &'a str, path: &str) -> Result<Self, InviteError> {
        let (scheme, rest) = uri.split_once("://").ok_or(InviteError::NotAnInvite)?;
        if !scheme.eq_ignore_ascii_case("spiral") {
            return Err(InviteError::NotAnInvite);
        }
        let query = rest.strip_prefix(path).ok_or(InviteError::NotAnInvite)?;

        let mut version = None;
        let mut fields = Fields {
            hosts: Vec::new(),
            port: None,
            pin: None,
            mdns: None,
            secret: None,
        };
        for part in query.split('&') {
            let (key, value) = part.split_once('=').ok_or(InviteError::Invalid("part"))?;
            match key {
                "v" => set_once(&mut version, "v", value)?,
                "host" => fields.hosts.push(value),
                "port" => set_once(&mut fields.port, "port", value)?,
                "pin" => set_once(&mut fields.pin, "pin", value)?,
                "mdns" => set_once(&mut fields.mdns, "mdns", value)?,
                "secret" => set_once(&mut fields.secret, "secret", value)?,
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
        Ok(fields)
    }

    /// The hosts, port, pin and `mdns` hint.
    fn address(&self) -> Result<HostAddresses, InviteError> {
        if self.hosts.is_empty() {
            return Err(InviteError::Missing("host"));
        }
        if self.hosts.len() > MAX_INVITE_HOSTS {
            return Err(InviteError::TooManyHosts);
        }
        let hosts = self
            .hosts
            .iter()
            .map(|host| {
                IpAddr::from_str(host)
                    .ok()
                    .filter(|ip| !ip.is_unspecified() && !ip.is_multicast())
                    .ok_or(InviteError::Invalid("host"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let port = self.port.ok_or(InviteError::Missing("port"))?;
        let port = is_decimal(port)
            .then(|| port.parse::<u16>().ok())
            .flatten()
            .filter(|&port| port != 0)
            .ok_or(InviteError::Invalid("port"))?;
        let pin = self.pin.ok_or(InviteError::Missing("pin"))?;
        let spki_sha256 = decode_32(pin).ok_or(InviteError::Invalid("pin"))?;
        let local_name = match self.mdns {
            None => None,
            Some(name) if is_local_name(name) => Some(name.to_owned()),
            Some(_) => return Err(InviteError::Invalid("mdns")),
        };
        Ok(HostAddresses {
            hosts,
            port,
            spki_sha256,
            local_name,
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

/// The body of `POST /v1/pair`, the claim: the invite's secret, the name the
/// host shows for this device, the device's nonce for the check code and its
/// install id. The host answers with a [`PairClaimResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRequest {
    pub secret: PairingSecret,
    /// Shown on the host ("Pair <name>?") and in its device list. The host
    /// cleans it with [`clean_device_name`].
    pub device_name: String,
    /// The device's nonce, new for each attempt. Both sides show
    /// [`pairing_check_code`] of it and the host's.
    pub nonce: PairingNonce,
    /// The device's own id, the same every time it pairs. A host that
    /// already has a pairing with it replaces that one. Optional: a device
    /// without one is always added as new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_id: Option<DeviceInstallId>,
}

/// The host's answer (202) to a claim with the right secret: the host has
/// asked the user "Pair <name>?", and the device should now show the check
/// code and wait with a [`PairWaitRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairClaimResponse {
    /// Which claim to wait for.
    pub attempt: PairingAttempt,
    /// The host's nonce for [`pairing_check_code`], picked after the
    /// device's own arrived.
    pub host_nonce: PairingNonce,
}

/// The body of `POST /v1/pair/wait`: the invite's secret again, and the
/// attempt from [`PairClaimResponse`]. The answer is a [`PairResponse`] once
/// the user approves, or a [`PairRefused`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairWaitRequest {
    pub secret: PairingSecret,
    pub attempt: PairingAttempt,
}

/// The body of `PUT /v1/devices/self`: what a paired device says about
/// itself each time it connects. The device owns its name, so the host takes
/// the one it gets here, numbered like a new device's if another paired
/// device has it. It is state, not an event: the latest one sent is what
/// counts, so a device sends it whenever it connects, changed or not.
///
/// Unknown keys are ignored, so later fields (such as the app's version)
/// don't break an older host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHello {
    /// The device's name now. The host cleans it with
    /// [`clean_device_name`].
    pub device_name: String,
    /// The device can store tracks for offline playback. Older clients
    /// leave it out: they can't.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_downloads: bool,
    /// Free space for downloads on the device, in bytes, when it knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes: Option<u64>,
    /// The size of the device's storage, in bytes, when it knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// What the device looks like, when it knows. One this build can't read
    /// counts as left out, so it never costs the rest of the hello.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_or_none"
    )]
    pub shape: Option<DeviceShape>,
    /// The customization kinds and fonts the device renders. Older clients
    /// leave it out: the host shows them nothing. One this build can't read
    /// counts as left out too.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_or_none"
    )]
    pub capabilities: Option<Capabilities>,
}

/// Roughly what a device looks like, for a host to draw a generic one. It
/// never names the model: the host needs no list of them, and draws nobody's
/// product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceShape {
    pub kind: DeviceKind,
    /// The screen's width and height in pixels, held upright.
    pub screen: [u32; 2],
    pub front: DeviceFront,
}

/// A kind this build doesn't know reads as a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Tablet,
    #[serde(other)]
    Phone,
}

/// What interrupts a device's screen. One this build doesn't know reads as
/// [`Plain`](Self::Plain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceFront {
    /// A wide cutout at the top: a notch or an island.
    Pill,
    /// A round camera hole at the top.
    Punch,
    /// No cutout, and thick borders above and below the screen.
    HomeButton,
    /// Nothing.
    #[serde(other)]
    Plain,
}

/// A field from a newer client that this build can't read becomes `None`
/// rather than failing the whole body.
fn readable_or_none<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient<T> {
        Readable(T),
        Unreadable(IgnoredAny),
    }
    Ok(match Lenient::<T>::deserialize(d)? {
        Lenient::Readable(value) => Some(value),
        Lenient::Unreadable(_) => None,
    })
}

/// The body of `POST /v1/devices/self/reconnect`, sent with the device's
/// token: a device that is already paired scanned the host's open code to
/// find it again. The host closes the code as used, and its UI says the
/// device reconnected. Nothing is paired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconnectRequest {
    /// The secret from the code the device scanned.
    pub secret: PairingSecret,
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

/// The body of the 403 `POST /v1/pair` and `POST /v1/pair/wait` answer to a
/// device that presented the right secret but was not paired. Only a holder of the secret gets
/// it: every request without one is a bare 401.
///
/// ```json
/// {"error": "pairing was not approved", "reason": "declined"}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRefused {
    /// For people and logs. Clients go by `reason`.
    pub error: String,
    pub reason: PairRefusedReason,
}

/// Why a pairing with the right secret was refused. The secret is spent in
/// every case: pairing again needs a new invite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairRefusedReason {
    /// The user said no on the host.
    Declined,
    /// The user didn't answer in time.
    TimedOut,
    /// The host closed or reopened its pairing window before the device was
    /// paired, such as when the user closed Add device or the host stopped.
    WindowClosed,
    /// Two requests presented the secret: someone else has the code. The
    /// host dropped the question and closed the window, and refused both.
    /// The device should say another device used the code, and that the
    /// user should decline on the host if it's still asking.
    Contested,
    /// A reason this build doesn't know, from a newer host.
    #[serde(other)]
    Unknown,
}

/// The most combining marks (Unicode Mn and Me) a name keeps on one base
/// character. More stack above and below the line, over the host's UI.
pub const MAX_MARKS_PER_CHARACTER: usize = 2;

/// A device name as a host keeps it, safe to show as plain text in host UI
/// such as "Pair <name>?". In order:
///
/// 1. Characters in Unicode general categories Cc (controls), Cf (format:
///    bidi embeddings, overrides and isolates, zero-width characters, the
///    BOM and the like), Zl and Zp (line and paragraph separators) are
///    dropped, so the name can't reorder or break the text around it.
///    Emoji built with a zero-width joiner come apart into their pieces.
/// 2. Characters that render as nothing are dropped: the Hangul fillers
///    (U+115F, U+1160, U+3164, U+FFA0), the braille blank (U+2800), the
///    combining grapheme joiner (U+034F), U+17B4 and U+17B5, and the
///    variation selectors (U+180B to U+180F, U+FE00 to U+FE0F, U+E0100 to
///    U+E01EF). U+FE0F is kept right after an emoji symbol (category So),
///    where it picks the emoji's color form.
/// 3. Surrounding whitespace is trimmed.
/// 4. Combining marks (Mn, Me) are kept only on a base character, at most
///    [`MAX_MARKS_PER_CHARACTER`] each, so none starts the name and none
///    piles up.
/// 5. The result is cut to its first [`MAX_DEVICE_NAME_GRAPHEMES`]
///    grapheme clusters, fewer if they would pass [`MAX_DEVICE_NAME_BYTES`],
///    and trailing whitespace trimmed again. A cut never splits a cluster,
///    so it never leaves half a flag or strips a letter's accent. (Emoji
///    built with a zero-width joiner were taken apart in step 1, so each of
///    their pieces counts.)
///
/// `None` unless something visible is left: a letter, number, symbol or
/// punctuation character (categories L, N, S and P).
pub fn clean_device_name(name: &str) -> Option<String> {
    let mut kept = String::with_capacity(name.len());
    let mut previous = None;
    for c in name.chars() {
        let category = get_general_category(c);
        let emoji_style = c == '\u{FE0F}' && previous == Some(GeneralCategory::OtherSymbol);
        if is_invisible_category(category) || (renders_as_nothing(c) && !emoji_style) {
            continue;
        }
        kept.push(c);
        previous = Some(category);
    }

    let mut marked = String::with_capacity(kept.len());
    // Marks on the current base character, or `None` before the first.
    let mut marks = None;
    for c in kept.trim().chars() {
        if matches!(
            get_general_category(c),
            GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark
        ) {
            match &mut marks {
                Some(count) if *count < MAX_MARKS_PER_CHARACTER => *count += 1,
                _ => continue,
            }
        } else {
            marks = Some(0);
        }
        marked.push(c);
    }

    let cleaned = cut_to_limits(&marked).trim_end();
    cleaned
        .chars()
        .any(|c| is_visible_category(get_general_category(c)))
        .then(|| cleaned.to_string())
}

/// Whether two device names look the same in a list: equal after Unicode
/// compatibility folding (NFKC), ignoring case and surrounding whitespace.
/// The desktop's `sameDeviceName` agrees.
pub fn same_device_name(a: &str, b: &str) -> bool {
    let fold = |name: &str| name.nfkc().collect::<String>().trim().to_lowercase();
    fold(a) == fold(b)
}

/// `name` if no name in `taken` looks the same ([`same_device_name`]),
/// otherwise the first free `name (2)`, `name (3)` and so on, so two devices
/// never share a name in the list. `name` is a cleaned name
/// ([`clean_device_name`]); it is cut, between grapheme clusters, as far as
/// the number needs to stay within the same limits.
pub fn unique_device_name(name: &str, taken: &[&str]) -> String {
    let free = |candidate: &str| !taken.iter().any(|t| same_device_name(t, candidate));
    if free(name) {
        return name.to_string();
    }
    (2..)
        .map(|n| {
            let suffix = format!(" ({n})");
            let room_graphemes = MAX_DEVICE_NAME_GRAPHEMES - suffix.len();
            let room_bytes = MAX_DEVICE_NAME_BYTES - suffix.len();
            format!(
                "{}{suffix}",
                cut_within(name, room_graphemes, room_bytes).trim_end()
            )
        })
        .find(|candidate| free(candidate))
        .expect("a finite list leaves a number free")
}

/// The longest prefix of whole grapheme clusters within both limits.
fn cut_to_limits(name: &str) -> &str {
    cut_within(name, MAX_DEVICE_NAME_GRAPHEMES, MAX_DEVICE_NAME_BYTES)
}

/// The longest prefix of whole grapheme clusters, at most `graphemes` of
/// them and `bytes` long.
fn cut_within(name: &str, graphemes: usize, bytes: usize) -> &str {
    let mut end = 0;
    for (count, (at, grapheme)) in name.grapheme_indices(true).enumerate() {
        let next = at + grapheme.len();
        if count == graphemes || next > bytes {
            break;
        }
        end = next;
    }
    &name[..end]
}

/// Cc, Cf, Zl and Zp: never shown as themselves.
fn is_invisible_category(category: GeneralCategory) -> bool {
    matches!(
        category,
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    )
}

/// Letters, numbers, symbols and punctuation.
fn is_visible_category(category: GeneralCategory) -> bool {
    use GeneralCategory::*;
    matches!(
        category,
        UppercaseLetter
            | LowercaseLetter
            | TitlecaseLetter
            | ModifierLetter
            | OtherLetter
            | DecimalNumber
            | LetterNumber
            | OtherNumber
            | MathSymbol
            | CurrencySymbol
            | ModifierSymbol
            | OtherSymbol
            | ConnectorPunctuation
            | DashPunctuation
            | OpenPunctuation
            | ClosePunctuation
            | InitialPunctuation
            | FinalPunctuation
            | OtherPunctuation
    )
}

/// Letters, symbols and marks that draw nothing on their own.
fn renders_as_nothing(c: char) -> bool {
    matches!(
        c,
        // Hangul fillers, the braille blank.
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{2800}'
        // Combining grapheme joiner, Khmer inherent vowels.
        | '\u{034F}' | '\u{17B4}' | '\u{17B5}'
        // Variation selectors.
        | '\u{180B}'..='\u{180F}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{E0100}'..='\u{E01EF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite() -> PairingInvite {
        PairingInvite {
            hosts: vec!["192.168.1.20".parse().unwrap(), "fd00::20".parse().unwrap()],
            port: 7878,
            spki_sha256: [7; 32],
            local_name: None,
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

    /// Odd but harmless forms parse; the secret and pin stay strict; huge
    /// input is refused in linear time.
    #[test]
    fn invite_parser_edge_cases() {
        let pin = URL_SAFE_NO_PAD.encode([7; 32]);
        let ok = |extra: &str| {
            format!("spiral://pair?v=1&host=10.0.0.1&port=7878&pin={pin}&secret={pin}{extra}")
        };
        assert!(PairingInvite::parse(&ok("")).is_ok());
        // Percent-encoding is never decoded.
        assert_eq!(
            PairingInvite::parse(&ok("").replace("v=1", "v=%31")),
            Err(InviteError::Invalid("v"))
        );
        assert_eq!(
            PairingInvite::parse(&ok("&")),
            Err(InviteError::Invalid("part"))
        );
        // An empty key is an unknown key.
        assert!(PairingInvite::parse(&ok("&=x")).is_ok());
        assert_eq!(
            PairingInvite::parse(&ok("").replace("v=1", "v=01")),
            Err(InviteError::UnsupportedVersion)
        );
        // Leading zeros in the port are harmless.
        assert_eq!(
            PairingInvite::parse(&ok("").replace("7878", "007878"))
                .unwrap()
                .port,
            7878
        );
        // IPv4-mapped IPv6 is accepted; the pin still protects.
        assert!(PairingInvite::parse(&ok("").replace("10.0.0.1", "::ffff:10.0.0.1")).is_ok());
        let started = std::time::Instant::now();
        assert!(PairingInvite::parse(&ok(&"&x=y".repeat(250_000))).is_ok());
        assert_eq!(
            PairingInvite::parse(&ok(&"&host=10.0.0.2".repeat(100_000))),
            Err(InviteError::TooManyHosts)
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn the_mdns_hint_round_trips_in_an_invite_and_old_parsers_skip_it() {
        let hinted = PairingInvite {
            local_name: Some("studio-mac.LOCAL".into()),
            ..invite()
        };
        let uri = hinted.to_uri();
        assert_eq!(PairingInvite::parse(&uri).unwrap(), hinted);
        // A parser from before `mdns` treats it as an unknown key: dropping
        // it leaves a valid invite with the same addresses.
        let without = uri.replace("&mdns=studio-mac.LOCAL", "");
        assert_eq!(PairingInvite::parse(&without).unwrap(), invite());
    }

    #[test]
    fn local_host_names_are_one_dns_label() {
        assert_eq!(
            local_host_name("Studio-Mac").as_deref(),
            Some("Studio-Mac.local")
        );
        assert_eq!(local_host_name("a").as_deref(), Some("a.local"));
        let longest = "a".repeat(63);
        assert!(local_host_name(&longest).is_some());
        for bad in [
            "",
            "-mac",
            "mac-",
            "studio mac",
            "studio.mac",
            "mac_mini",
            "Bryan’s-Mac",
            &"a".repeat(64),
        ] {
            assert_eq!(local_host_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_paired_client_takes_new_addresses_only_from_its_own_host() {
        let moved = HostAddresses {
            hosts: vec!["10.0.0.5".parse().unwrap()],
            port: 7979,
            spki_sha256: [7; 32],
            local_name: Some("Studio-Mac.local".into()),
        };
        let invite = PairingInvite {
            hosts: moved.hosts.clone(),
            port: moved.port,
            spki_sha256: [7; 32],
            local_name: moved.local_name.clone(),
            secret: PairingSecret::from_bytes([9; 32]),
        };
        let scanned = PairingInvite::parse(&invite.to_uri()).unwrap();
        // The same host: its new addresses, the secret unused.
        assert_eq!(scanned.addresses_for(&[7; 32]), Some(moved));
        // Another host's invite: pair normally instead.
        assert_eq!(scanned.addresses_for(&[8; 32]), None);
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

    /// Every Cf character goes, not just a list of the usual ones.
    #[test]
    fn format_characters_are_dropped_by_category() {
        for c in [
            '\u{0600}',  // Arabic number sign
            '\u{0605}',  // Arabic number mark above
            '\u{06DD}',  // Arabic end of ayah
            '\u{070F}',  // Syriac abbreviation mark
            '\u{0890}',  // Arabic pound mark above
            '\u{08E2}',  // Arabic disputed end of ayah
            '\u{110BD}', // Kaithi number sign
            '\u{13430}', // Egyptian hieroglyph vertical joiner
            '\u{1BCA0}', // shorthand format letter overlap
            '\u{1D173}', // musical symbol begin beam
            '\u{0085}',  // next line (Cc)
        ] {
            assert_eq!(
                clean_device_name(&format!("a{c}b")).as_deref(),
                Some("ab"),
                "U+{:04X}",
                c as u32
            );
        }
    }

    /// A name that would show as "Pair ?" is no name.
    #[test]
    fn names_that_render_as_nothing_are_refused() {
        for name in [
            "\u{3164}",
            "\u{115F}\u{1160}",
            "\u{FFA0}",
            "\u{2800}",
            "\u{FE0F}",
            "\u{034F}",
            "\u{17B5}",
            "\u{180B}",
            "\u{E0100}",
            "\u{0301}\u{0301}",
            "\u{3164} \u{2800} \u{FE0F}",
            "\u{3000}\u{3000}",
        ] {
            assert_eq!(clean_device_name(name), None, "{:?}", name.escape_unicode());
        }
        // Fillers around a real name go; the name stays.
        assert_eq!(
            clean_device_name("\u{3164}Phone\u{2800}").as_deref(),
            Some("Phone")
        );
    }

    #[test]
    fn combining_marks_are_capped_per_character() {
        let flood: String = std::iter::once('Y')
            .chain(std::iter::repeat_n('\u{0346}', 30))
            .chain(std::iter::repeat_n('\u{0360}', 33))
            .collect();
        assert_eq!(
            clean_device_name(&flood).as_deref(),
            Some("Y\u{0346}\u{0346}")
        );
        // Each base gets its own allowance; enclosing marks count too.
        assert_eq!(
            clean_device_name("e\u{0301}\u{0302}\u{0303}x\u{20DD}\u{20DD}\u{20DD}").as_deref(),
            Some("e\u{0301}\u{0302}x\u{20DD}\u{20DD}")
        );
        // A mark with nothing to sit on, even after trimming, goes.
        assert_eq!(
            clean_device_name(" \u{0301}Phone").as_deref(),
            Some("Phone")
        );
        // Ordinary accents and scripts that use marks are untouched.
        for name in ["Cafe\u{0301}", "नमस्ते", "Ḱ̂"] {
            assert_eq!(clean_device_name(name).as_deref(), Some(name));
        }
    }

    #[test]
    fn an_emoji_keeps_its_color_selector() {
        assert_eq!(
            clean_device_name("\u{2764}\u{FE0F} Phone").as_deref(),
            Some("\u{2764}\u{FE0F} Phone")
        );
        // After anything but an emoji symbol, or twice, it goes.
        assert_eq!(clean_device_name("a\u{FE0F}").as_deref(), Some("a"));
        assert_eq!(
            clean_device_name("\u{2764}\u{FE0F}\u{FE0F}").as_deref(),
            Some("\u{2764}\u{FE0F}")
        );
        assert_eq!(
            clean_device_name("\u{2764}\u{FE0E}").as_deref(),
            Some("\u{2764}")
        );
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

        // Bidi controls that would reorder "Pair <name>?" around the name.
        assert_eq!(
            clean_device_name("Phone\u{202E}?riaP"),
            Some("Phone?riaP".into())
        );
        for c in [
            '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
            '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
        ] {
            assert_eq!(
                clean_device_name(&format!("a{c}b")),
                Some("ab".into()),
                "U+{:04X}",
                c as u32
            );
        }
        // Zero-width and other invisible characters, and the BOM.
        for c in [
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{2060}',
            '\u{FEFF}',
            '\u{00AD}',
            '\u{2028}',
            '\u{2029}',
            '\u{E0001}',
            '\u{E007F}',
        ] {
            assert_eq!(
                clean_device_name(&format!("a{c}b")),
                Some("ab".into()),
                "U+{:04X}",
                c as u32
            );
        }
        // A name of nothing but them is no name; around spaces they don't
        // stop the trim.
        assert_eq!(clean_device_name("\u{FEFF}\u{200B}\u{202E}"), None);
        assert_eq!(
            clean_device_name("\u{200B} Phone \u{2069}"),
            Some("Phone".into())
        );
        // Visible text is kept, other scripts and emoji included.
        assert_eq!(
            clean_device_name("Café 📱 هاتف 電話"),
            Some("Café 📱 هاتف 電話".into())
        );
        let long = "é".repeat(100);
        assert_eq!(graphemes(&clean_device_name(&long).unwrap()), 64);
        // A cut that lands after a space doesn't leave it dangling.
        let spaced = format!("{} b", "a".repeat(MAX_DEVICE_NAME_GRAPHEMES - 1));
        assert_eq!(
            clean_device_name(&spaced).unwrap(),
            "a".repeat(MAX_DEVICE_NAME_GRAPHEMES - 1)
        );
    }

    #[test]
    fn pair_refusals_read_and_write_their_reason() {
        for (reason, text) in [
            (PairRefusedReason::Declined, "declined"),
            (PairRefusedReason::TimedOut, "timed_out"),
            (PairRefusedReason::WindowClosed, "window_closed"),
            (PairRefusedReason::Contested, "contested"),
        ] {
            let refused = PairRefused {
                error: "pairing was not approved".into(),
                reason,
            };
            let json = serde_json::to_value(&refused).unwrap();
            assert_eq!(
                json,
                serde_json::json!({ "error": "pairing was not approved", "reason": text })
            );
            assert_eq!(
                serde_json::from_value::<PairRefused>(json).unwrap(),
                refused
            );
        }
        // A reason from a newer host still reads.
        let newer: PairRefused =
            serde_json::from_str(r#"{"error":"no","reason":"busy_elsewhere"}"#).unwrap();
        assert_eq!(newer.reason, PairRefusedReason::Unknown);
    }

    fn graphemes(name: &str) -> usize {
        name.graphemes(true).count()
    }

    /// Every cleaned name is within both limits, and is cut only between
    /// grapheme clusters: what's kept is a prefix of the cleaned whole.
    fn assert_within_limits(name: &str) -> String {
        let cleaned = clean_device_name(name).unwrap();
        assert!(
            graphemes(&cleaned) <= MAX_DEVICE_NAME_GRAPHEMES,
            "{cleaned}"
        );
        assert!(cleaned.len() <= MAX_DEVICE_NAME_BYTES, "{cleaned}");
        cleaned
    }

    #[test]
    fn wide_characters_count_once_and_stay_within_the_byte_cap() {
        // CJK: 3 bytes each, 64 of them fit.
        let cjk = assert_within_limits(&"電".repeat(100));
        assert_eq!(cjk, "電".repeat(64));
        // 4-byte characters: the byte cap is met at 64 exactly.
        let wide = assert_within_limits(&"𠀀".repeat(100));
        assert_eq!(wide, "𠀀".repeat(64));
        // An emoji with a skin tone: one grapheme of 8 bytes, so the byte
        // cap cuts first, between them.
        let waving = "👋🏽";
        let tones = assert_within_limits(&waving.repeat(64));
        assert_eq!(tones, waving.repeat(MAX_DEVICE_NAME_BYTES / waving.len()));
        assert_eq!(graphemes(&tones), 32);
        // Flags are pairs of regional indicators: never cut in half.
        let flags = assert_within_limits(&format!("a{}", "🇯🇵".repeat(80)));
        assert_eq!(flags, format!("a{}", "🇯🇵".repeat(31)));
    }

    #[test]
    fn zwj_sequences_come_apart_and_each_piece_counts() {
        let family = "👩\u{200D}👩\u{200D}👧\u{200D}👦";
        assert_eq!(clean_device_name(family).unwrap(), "👩👩👧👦");
        let cleaned = assert_within_limits(&family.repeat(40));
        assert_eq!(graphemes(&cleaned), 64);
        assert_eq!(cleaned, "👩👩👧👦".repeat(16));
    }

    #[test]
    fn combining_marks_stay_on_their_letter_through_the_cut() {
        // Two marks are kept per letter, the rest dropped, and a cut never
        // separates a letter from its marks.
        let marked = "e\u{0301}\u{0323}\u{0302}";
        let cleaned = assert_within_limits(&marked.repeat(100));
        assert_eq!(cleaned, "e\u{0301}\u{0323}".repeat(51));
        assert!(cleaned.len() <= MAX_DEVICE_NAME_BYTES);
        // Spacing marks (Mc) aren't capped per letter, so one cluster can
        // be any length: the byte cap bounds it. One cluster over the cap is
        // no name at all, rather than half of one.
        let devanagari = format!("क{}", "\u{093F}".repeat(200));
        assert_eq!(clean_device_name(&devanagari), None);
        let short = format!("कि ab{}", "\u{093F}".repeat(200));
        assert_eq!(assert_within_limits(&short), "कि a");
        // Conjoining Hangul jamo make one cluster however long the run.
        let jamo = format!("ab{}", "\u{1100}".repeat(200));
        assert_eq!(assert_within_limits(&jamo), "ab");
    }

    #[test]
    fn bidi_controls_never_count_or_survive_the_cut() {
        let tricky = format!("\u{202E}{}\u{2066}x\u{2069}", "a".repeat(70));
        let cleaned = assert_within_limits(&tricky);
        assert_eq!(cleaned, "a".repeat(64));
        assert!(!cleaned
            .chars()
            .any(|c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')));
    }

    #[test]
    fn a_name_already_taken_gets_the_next_free_number() {
        assert_eq!(unique_device_name("iPhone", &[]), "iPhone");
        assert_eq!(unique_device_name("iPhone", &["iPad"]), "iPhone");
        assert_eq!(unique_device_name("iPhone", &["iPhone"]), "iPhone (2)");
        assert_eq!(
            unique_device_name("iPhone", &["iPhone", "iPhone (2)"]),
            "iPhone (3)"
        );
        // A gap is filled: the first free number, not one past the highest.
        assert_eq!(
            unique_device_name("iPhone", &["iPhone", "iPhone (3)"]),
            "iPhone (2)"
        );
    }

    #[test]
    fn names_that_look_the_same_count_as_taken() {
        assert!(same_device_name("Bryan's iPhone", " bryan's iphone"));
        assert!(same_device_name("\u{FF49}\u{FF30}\u{FF41}\u{FF44}", "iPad"));
        assert!(!same_device_name("iPad", "iPad 2"));
        assert_eq!(unique_device_name("iphone", &["iPhone"]), "iphone (2)");
        assert_eq!(
            unique_device_name("iPhone", &["IPHONE", "iphone (2)"]),
            "iPhone (3)"
        );
    }

    #[test]
    fn the_number_fits_within_the_name_limits() {
        let long = "a".repeat(MAX_DEVICE_NAME_GRAPHEMES);
        let numbered = unique_device_name(&long, &[&long]);
        assert!(numbered.ends_with(" (2)"), "{numbered}");
        assert_eq!(numbered.graphemes(true).count(), MAX_DEVICE_NAME_GRAPHEMES);
        // A whole flag (two code points) is cut, never half of one.
        let flags = "\u{1F1EF}\u{1F1F5}".repeat(MAX_DEVICE_NAME_GRAPHEMES);
        let flags = clean_device_name(&flags).unwrap();
        let numbered = unique_device_name(&flags, &[&flags]);
        assert!(numbered.len() <= MAX_DEVICE_NAME_BYTES);
        assert_eq!(
            clean_device_name(&numbered).as_deref(),
            Some(numbered.as_str())
        );
    }
}
