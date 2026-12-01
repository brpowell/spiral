//! The host's TLS identity: one P-256 key per host install.
//!
//! Clients pin the SHA-256 of the key's SubjectPublicKeyInfo (SPKI), which
//! the pairing QR code carries. They pin the key, not the certificate, so the
//! certificate is minted fresh from the stored key every time the identity
//! loads and is never stored. Its names and dates don't matter to a pinning
//! client.
//!
//! The key belongs to the install, not the library: the host keeps it outside
//! the Spiral folder, so a copied library never gives two hosts one identity.
//!
//! Whoever can replace the key can impersonate the host, so on Unix the key
//! is only loaded from a folder owned by the current user that no one else
//! can write, from a regular file (not a symlink) owned by the current user
//! with mode 0600. Anything else is an error, and the key is left as it is.
//! On Windows the key relies on the folder's ACL: keep it in a per-user
//! folder such as the app's local app data.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rcgen::{
    CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose, PublicKeyData,
    PKCS_ECDSA_P256_SHA256,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The key file [`HostIdentity::load_or_create`] uses.
pub const IDENTITY_FILE: &str = "identity.key";

/// The certificate's only subject alternative name. Clients check the key
/// pin, not the name, so it only has to be well formed.
const CERT_NAME: &str = "spiral-host";

/// Why an identity couldn't be loaded or created.
#[derive(Debug)]
pub enum IdentityError {
    /// Reading, creating or writing the key file failed.
    Io { path: PathBuf, source: io::Error },
    /// The key file exists but isn't a PKCS#8 P-256 key. It is left as it
    /// is: replacing it would silently unpair every client.
    InvalidKey { path: PathBuf, reason: String },
    /// The key file or its folder could be changed by someone else, so the
    /// key can't be trusted. Nothing was changed; `reason` says how to fix it.
    Insecure { path: PathBuf, reason: String },
    /// Minting the certificate or building the TLS config failed.
    Tls(String),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdentityError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            IdentityError::InvalidKey { path, reason } => write!(
                f,
                "{} is not a valid host identity key ({reason}); move it aside to create a new \
                 one, which unpairs every client",
                path.display()
            ),
            IdentityError::Insecure { path, reason } => write!(
                f,
                "refusing the host identity at {}: {reason}",
                path.display()
            ),
            IdentityError::Tls(reason) => write!(f, "host TLS identity: {reason}"),
        }
    }
}

impl std::error::Error for IdentityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            IdentityError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The host's key, a certificate minted from it, and the key's pin.
pub struct HostIdentity {
    key_der: PrivatePkcs8KeyDer<'static>,
    cert_der: CertificateDer<'static>,
    spki_sha256: [u8; 32],
}

impl fmt::Debug for HostIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostIdentity")
            .field("spki_sha256", &self.spki_sha256_hex())
            .finish_non_exhaustive()
    }
}

impl HostIdentity {
    /// Loads the key from [`IDENTITY_FILE`] in `dir`, or on first run
    /// creates `dir` and a new key there.
    pub fn load_or_create(dir: &Path) -> Result<Self, IdentityError> {
        Self::load_or_create_file(&dir.join(IDENTITY_FILE))
    }

    /// Loads the key from `path`, or on first run generates a P-256 key and
    /// stores it there as PKCS#8 PEM, creating the parent folder if needed.
    ///
    /// The new key is written to a temp file next to `path` and then linked
    /// into place, so `path` never holds a half-written key, and if two
    /// processes race, both end up with the key that won. On Unix the file
    /// is 0600 and a folder this creates is 0700. A file that exists but
    /// doesn't parse, or fails the checks in the module docs, is an error,
    /// never replaced.
    pub fn load_or_create_file(path: &Path) -> Result<Self, IdentityError> {
        let io_err = |source| IdentityError::Io {
            path: path.to_path_buf(),
            source,
        };
        let dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        create_private_dir(dir).map_err(|source| IdentityError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        check_folder(dir)?;
        if let Some(pem) = read_key_file(path)? {
            return Self::from_pem(path, &pem);
        }
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| IdentityError::Tls(format!("generating a key: {e}")))?;
        // tempfile creates the file 0600 on Unix.
        let mut tmp = tempfile::Builder::new()
            .prefix(".identity-")
            .suffix(".tmp")
            .tempfile_in(dir)
            .map_err(|source| IdentityError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        tmp.write_all(key.serialize_pem().as_bytes())
            .and_then(|()| tmp.as_file().sync_all())
            .map_err(io_err)?;
        match tmp.persist_noclobber(path) {
            Ok(_) => {
                sync_dir(dir);
                tracing::info!(path = %path.display(), "created a new host identity");
                Self::from_key(key)
            }
            // Another process created it first: use theirs.
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                let pem =
                    read_key_file(path)?.ok_or_else(|| io_err(io::ErrorKind::NotFound.into()))?;
                Self::from_pem(path, &pem)
            }
            Err(e) => Err(io_err(e.error)),
        }
    }

    fn from_pem(path: &Path, pem: &[u8]) -> Result<Self, IdentityError> {
        let invalid = |reason: String| IdentityError::InvalidKey {
            path: path.to_path_buf(),
            reason,
        };
        let pem = std::str::from_utf8(pem).map_err(|_| invalid("not text".into()))?;
        let key = KeyPair::from_pkcs8_pem_and_sign_algo(pem, &PKCS_ECDSA_P256_SHA256)
            .map_err(|e| invalid(e.to_string()))?;
        Self::from_key(key)
    }

    /// Mints a certificate for `key`. It is self-signed, valid from 1975 to
    /// 4096 so the client's clock never matters, and names [`CERT_NAME`].
    fn from_key(key: KeyPair) -> Result<Self, IdentityError> {
        let tls = |e: rcgen::Error| IdentityError::Tls(format!("minting the certificate: {e}"));
        let mut params = CertificateParams::new(vec![CERT_NAME.to_string()]).map_err(tls)?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "Spiral host");
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = params.self_signed(&key).map_err(tls)?;
        let spki = key.subject_public_key_info();
        let digest = ring::digest::digest(&ring::digest::SHA256, &spki);
        Ok(HostIdentity {
            key_der: PrivatePkcs8KeyDer::from(key.serialize_der()),
            cert_der: cert.der().clone(),
            spki_sha256: digest.as_ref().try_into().expect("SHA-256 is 32 bytes"),
        })
    }

    /// The certificate this load minted, DER. Not stored anywhere; the next
    /// load mints another from the same key.
    pub fn certificate_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }

    /// SHA-256 of the key's SubjectPublicKeyInfo DER: what clients pin.
    pub fn spki_sha256(&self) -> [u8; 32] {
        self.spki_sha256
    }

    /// The pin as standard base64.
    pub fn spki_sha256_base64(&self) -> String {
        STANDARD.encode(self.spki_sha256)
    }

    /// The pin in the form `curl --pinnedpubkey` takes: `sha256//<base64>`.
    pub fn curl_pin(&self) -> String {
        format!("sha256//{}", self.spki_sha256_base64())
    }

    /// The pin as unpadded base64url, compact enough for a QR code.
    pub fn spki_sha256_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.spki_sha256)
    }

    /// The pin as lowercase hex.
    pub fn spki_sha256_hex(&self) -> String {
        self.spki_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A TLS 1.3 server config for this identity on the ring provider,
    /// offering HTTP/2 and HTTP/1.1 over ALPN. Every client speaks 1.3. No client certificates: clients
    /// authenticate with bearer tokens inside the TLS session.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, IdentityError> {
        let tls = |e: rustls::Error| IdentityError::Tls(e.to_string());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls)?
            .with_no_client_auth()
            .with_single_cert(
                vec![self.cert_der.clone()],
                PrivateKeyDer::Pkcs8(self.key_der.clone_key()),
            )
            .map_err(tls)?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// Creates `dir` and any missing parents; on Unix, the ones it creates are
/// 0700. An existing folder is left as it is.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Flushes the new directory entry, so a crash right after first run
/// doesn't lose the key the host already handed out. Best effort.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(e) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        tracing::debug!(dir = %dir.display(), error = %e, "couldn't sync the identity folder");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// A key file is a few hundred bytes; anything this big isn't one.
const MAX_KEY_FILE: u64 = 64 * 1024;

/// The key file's contents, or `None` if there is no file. On Unix it must
/// be a regular file, not a symlink, owned by the current user, mode 0600.
fn read_key_file(path: &Path) -> Result<Option<Vec<u8>>, IdentityError> {
    let io_err = |source| IdentityError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(insecure(
                path,
                "it is a symbolic link; replace it with the key file itself",
            ))
        }
        Err(e) => return Err(io_err(e)),
    };
    let meta = file.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err(insecure(path, "it is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != current_uid() {
            return Err(insecure(
                path,
                "it is owned by another user; only the user running the host may own it",
            ));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(insecure(
                path,
                &format!(
                    "other users can read or write it (mode {:o}); run `chmod 600` on it",
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    let mut pem = Vec::new();
    file.take(MAX_KEY_FILE + 1)
        .read_to_end(&mut pem)
        .map_err(io_err)?;
    if pem.len() as u64 > MAX_KEY_FILE {
        return Err(IdentityError::InvalidKey {
            path: path.to_path_buf(),
            reason: "far too large".into(),
        });
    }
    Ok(Some(pem))
}

/// On Unix, refuses a key folder that another user owns or can write, since
/// they could swap the key.
fn check_folder(dir: &Path) -> Result<(), IdentityError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(dir).map_err(|source| IdentityError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        if !meta.is_dir() {
            return Err(insecure(dir, "it is not a folder"));
        }
        if meta.uid() != current_uid() {
            return Err(insecure(
                dir,
                "the folder is owned by another user; use a folder of your own",
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(insecure(
                dir,
                &format!(
                    "other users can write to the folder (mode {:o}); run `chmod 700` on it",
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn insecure(path: &Path, reason: &str) -> IdentityError {
    IdentityError::Insecure {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and can't fail.
    unsafe { libc::geteuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SubjectPublicKeyInfo inside a certificate, found by walking its
    /// DER by hand rather than asking rcgen, so the pin is checked against
    /// what a client actually sees on the wire.
    fn spki_from_certificate(cert: &[u8]) -> &[u8] {
        /// Splits one DER element off `der`: (whole element, its contents, rest).
        fn element(der: &[u8]) -> (&[u8], &[u8], &[u8]) {
            let (len, header) = match der[1] {
                n if n < 0x80 => (n as usize, 2),
                n => {
                    let count = (n & 0x7f) as usize;
                    let len = der[2..2 + count]
                        .iter()
                        .fold(0usize, |acc, b| (acc << 8) | *b as usize);
                    (len, 2 + count)
                }
            };
            let end = header + len;
            (&der[..end], &der[header..end], &der[end..])
        }
        let (_, certificate, _) = element(cert);
        let (_, tbs, _) = element(certificate);
        let mut rest = tbs;
        // version [0] (optional), serial, signature, issuer, validity, subject
        if rest[0] == 0xa0 {
            rest = element(rest).2;
        }
        for _ in 0..5 {
            rest = element(rest).2;
        }
        assert_eq!(rest[0], 0x30, "SubjectPublicKeyInfo is a SEQUENCE");
        element(rest).0
    }

    /// Writes `contents` to `path` as the host would: mode 0600 on Unix.
    fn write_private(path: &Path, contents: &[u8]) {
        std::fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn the_key_survives_a_reload_and_the_certificate_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let first = HostIdentity::load_or_create(dir.path()).unwrap();
        let pem = std::fs::read_to_string(dir.path().join(IDENTITY_FILE)).unwrap();
        assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----"), "{pem}");

        let second = HostIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(first.spki_sha256(), second.spki_sha256());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(IDENTITY_FILE)).unwrap(),
            pem
        );
        // Only the key is stored; the folder holds nothing else.
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(files.len(), 1);

        let other = HostIdentity::load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        assert_ne!(first.spki_sha256(), other.spki_sha256());
    }

    #[test]
    fn the_pin_is_the_hash_of_the_certificates_public_key() {
        let dir = tempfile::tempdir().unwrap();
        let identity = HostIdentity::load_or_create(dir.path()).unwrap();
        let spki = spki_from_certificate(identity.certificate_der());
        let expected = ring::digest::digest(&ring::digest::SHA256, spki);
        assert_eq!(identity.spki_sha256(), expected.as_ref());

        assert_eq!(
            identity.curl_pin(),
            format!("sha256//{}", STANDARD.encode(expected))
        );
        assert_eq!(
            identity.spki_sha256_base64url(),
            URL_SAFE_NO_PAD.encode(expected)
        );
        assert_eq!(identity.spki_sha256_hex().len(), 64);
        assert!(identity
            .spki_sha256_hex()
            .starts_with(&format!("{:02x}", expected.as_ref()[0])));
        assert!(!format!("{identity:?}").contains("PRIVATE"));
    }

    #[cfg(unix)]
    #[test]
    fn the_key_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("host");
        HostIdentity::load_or_create(&dir).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join(IDENTITY_FILE)), 0o600);
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn a_corrupt_key_is_an_error_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(IDENTITY_FILE);
        let truncated = {
            HostIdentity::load_or_create(dir.path()).unwrap();
            let pem = std::fs::read(&path).unwrap();
            pem[..pem.len() / 2].to_vec()
        };
        let p384 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384)
            .unwrap()
            .serialize_pem()
            .into_bytes();
        for contents in [
            b"".to_vec(),
            b"not a key".to_vec(),
            vec![0xff, 0xfe, 0x00],
            truncated,
            p384,
        ] {
            write_private(&path, &contents);
            let err = HostIdentity::load_or_create(dir.path()).unwrap_err();
            assert!(matches!(err, IdentityError::InvalidKey { .. }), "{err}");
            assert_eq!(std::fs::read(&path).unwrap(), contents);
        }
    }

    #[test]
    fn a_named_key_file_works_too() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("host.pem");
        let first = HostIdentity::load_or_create_file(&path).unwrap();
        let second = HostIdentity::load_or_create_file(&path).unwrap();
        assert_eq!(first.spki_sha256(), second.spki_sha256());
        first.server_config().unwrap();
    }

    /// A key someone else could have planted or can still swap is refused,
    /// and nothing is replaced.
    #[cfg(unix)]
    #[test]
    fn a_key_others_could_control_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let set_mode = |p: &Path, mode| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let root = tempfile::tempdir().unwrap();
        let planted = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .unwrap()
            .serialize_pem();

        // A symlink to a key elsewhere, even a private one.
        let dir = root.path().join("linked");
        std::fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o700);
        let elsewhere = root.path().join("attacker.pem");
        write_private(&elsewhere, planted.as_bytes());
        std::os::unix::fs::symlink(&elsewhere, dir.join(IDENTITY_FILE)).unwrap();
        let err = HostIdentity::load_or_create(&dir).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        // A dangling one too: refused, not replaced.
        std::fs::remove_file(&elsewhere).unwrap();
        let err = HostIdentity::load_or_create(&dir).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert!(std::fs::symlink_metadata(dir.join(IDENTITY_FILE))
            .unwrap()
            .file_type()
            .is_symlink());

        // A folder other users can write.
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        set_mode(&shared, 0o777);
        write_private(&shared.join(IDENTITY_FILE), planted.as_bytes());
        let err = HostIdentity::load_or_create(&shared).unwrap_err();
        assert!(err.to_string().contains("chmod 700"), "{err}");
        // Empty, it is refused before a key is written there.
        std::fs::remove_file(shared.join(IDENTITY_FILE)).unwrap();
        HostIdentity::load_or_create(&shared).unwrap_err();
        assert!(!shared.join(IDENTITY_FILE).exists());

        // A key other users can read.
        let readable = root.path().join("readable");
        HostIdentity::load_or_create(&readable).unwrap();
        set_mode(&readable.join(IDENTITY_FILE), 0o644);
        let err = HostIdentity::load_or_create(&readable).unwrap_err();
        assert!(err.to_string().contains("chmod 600"), "{err}");
        assert!(matches!(err, IdentityError::Insecure { .. }));
    }
}
