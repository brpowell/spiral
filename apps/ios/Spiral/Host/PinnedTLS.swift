import CryptoKit
import Foundation
import Security

/// The pin of a host key: SHA-256 of its SubjectPublicKeyInfo DER, as
/// `HostIdentity::spki_sha256` in `libs/host-api/src/identity.rs` computes it.
enum SPKI {
    /// The DER that comes before the 65-byte uncompressed point in a P-256
    /// SubjectPublicKeyInfo: SEQUENCE { SEQUENCE { id-ecPublicKey, prime256v1 }, BIT STRING }.
    static let p256Header: [UInt8] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01,
        0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ]

    /// The pin of a P-256 public key, or nil for any other kind of key.
    static func sha256(of key: SecKey) -> Data? {
        guard let attributes = SecKeyCopyAttributes(key) as? [CFString: Any],
              attributes[kSecAttrKeyType] as? String == kSecAttrKeyTypeECSECPrimeRandom as String,
              attributes[kSecAttrKeySizeInBits] as? Int == 256,
              let point = SecKeyCopyExternalRepresentation(key, nil) as Data?,
              point.count == 65, point.first == 0x04
        else { return nil }
        return Data(SHA256.hash(data: Data(p256Header) + point))
    }

    static func sha256(of certificate: SecCertificate) -> Data? {
        SecCertificateCopyKey(certificate).flatMap(sha256(of:))
    }
}

/// Trusts a server only if its leaf certificate's key has the pinned SPKI
/// SHA-256. Never falls back to system trust, and never trusts by address.
final class PinningDelegate: NSObject, URLSessionDelegate, @unchecked Sendable {
    let pin: Data
    private let lock = NSLock()
    private var _otherKeys = 0

    init(pin: Data) {
        self.pin = pin
    }

    /// How many times a server presented a key other than the pinned one.
    /// A request compares it before and after to learn whether its own
    /// connection was refused for the key.
    var otherKeys: Int {
        lock.withLock { _otherKeys }
    }

    func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge
    ) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust
        else {
            // The host asks for nothing else, so nothing else is answered.
            return (.cancelAuthenticationChallenge, nil)
        }
        guard let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = chain.first,
              let presented = SPKI.sha256(of: leaf),
              constantTimeEqual(presented, pin)
        else {
            lock.withLock { _otherKeys += 1 }
            return (.cancelAuthenticationChallenge, nil)
        }
        return (.useCredential, URLCredential(trust: trust))
    }
}

func constantTimeEqual(_ a: Data, _ b: Data) -> Bool {
    guard a.count == b.count else { return false }
    var difference: UInt8 = 0
    for (x, y) in zip(a, b) { difference |= x ^ y }
    return difference == 0
}
