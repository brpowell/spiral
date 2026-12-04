import Security
import XCTest
@testable import Spiral

final class PinTests: XCTestCase {
    /// A certificate `HostIdentity::load_or_create` minted, and the pin
    /// `HostIdentity::spki_sha256_base64url` gave for it, both from the Rust side.
    static let rustCertificate = """
        MIIBbjCCARWgAwIBAgIUAmD3tXG8rxlqLPOtWGz1/LjMvJUwCgYIKoZIzj0EAwIwFjEUMBIGA1UEAwwLU3Bp\
        cmFsIGhvc3QwIBcNNzUwMTAxMDAwMDAwWhgPNDA5NjAxMDEwMDAwMDBaMBYxFDASBgNVBAMMC1NwaXJhbCBo\
        b3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEnIouGbzpoxJfv/eCy/852CoxsFwStMXhTEFIN4/6Z3by\
        k3tp5s91sto84kFExzhgg5zDVVbx/EWqaNHTmZA8Y6M/MD0wFgYDVR0RBA8wDYILc3BpcmFsLWhvc3QwDgYD\
        VR0PAQH/BAQDAgeAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMAoGCCqGSM49BAMCA0cAMEQCIA8BUue5nyMyFXmt\
        zckB6BdX81J1EBzE+GapIq2CXckmAiAIZIYIG0nG3cVj7iTcIibfgjYQetDMrBN20kCI0Hj1Zw==
        """
    static let rustPin = "q2y3z8j7p8W618kYCsvq8pf-je5zfkNKvXhEMypjXeY"

    func testPinMatchesTheRustSide() throws {
        let der = try XCTUnwrap(Data(base64Encoded: Self.rustCertificate))
        let certificate = try XCTUnwrap(SecCertificateCreateWithData(nil, der as CFData))
        let pin = try XCTUnwrap(SPKI.sha256(of: certificate))
        XCTAssertEqual(base64url(pin), Self.rustPin)
    }

    func testOtherKeyKindsHaveNoPin() throws {
        let attributes: [CFString: Any] = [kSecAttrKeyType: kSecAttrKeyTypeRSA, kSecAttrKeySizeInBits: 2048]
        let key = try XCTUnwrap(SecKeyCreateRandomKey(attributes as CFDictionary, nil))
        XCTAssertNil(SPKI.sha256(of: try XCTUnwrap(SecKeyCopyPublicKey(key))))
    }

    func testConstantTimeEqual() {
        XCTAssertTrue(constantTimeEqual(Data([1, 2, 3]), Data([1, 2, 3])))
        XCTAssertFalse(constantTimeEqual(Data([1, 2, 3]), Data([1, 2, 4])))
        XCTAssertFalse(constantTimeEqual(Data([1, 2, 3]), Data([1, 2])))
    }
}

/// The check code must match `pairing_check_code` in Rust: the same values as
/// `the_check_code_is_pinned` in `libs/sync/tests/protocol_json.rs`.
final class PairingCheckTests: XCTestCase {
    func testTheCodeMatchesTheRustOne() {
        let secret = Data(repeating: 9, count: 32)
        func code(_ device: UInt8, _ host: UInt8) -> String {
            PairingCheck.code(secret: secret, deviceNonce: Data(repeating: device, count: 32),
                              hostNonce: Data(repeating: host, count: 32))
        }
        XCTAssertEqual(code(7, 5), "1166")
        // Either nonce changes it.
        XCTAssertEqual(code(8, 5), "6272")
        XCTAssertEqual(code(7, 6), "6551")
    }

    func testReadsAClaim() {
        let attempt = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM"
        let hostNonce = "BQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU"
        let body = #"{"attempt":"\#(attempt)","host_nonce":"\#(hostNonce)"}"#
        XCTAssertEqual(PairClaim.from(body: Data(body.utf8)),
                       PairClaim(attempt: attempt, hostNonce: Data(repeating: 5, count: 32)))
        for bad in [#"{"attempt":"short","host_nonce":"\#(hostNonce)"}"#,
                    #"{"attempt":"\#(attempt)"}"#, "not json"] {
            XCTAssertNil(PairClaim.from(body: Data(bad.utf8)), bad)
        }
    }

    func testEachAttemptHasItsOwnNonce() {
        let a = PairingCheck.newNonce(), b = PairingCheck.newNonce()
        XCTAssertEqual(a.count, 32)
        XCTAssertNotEqual(a, b)
    }
}

final class PairingInviteTests: XCTestCase {
    static let pin = PinTests.rustPin
    static let secret = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"

    func testParsesAnInvite() throws {
        let code = try PairingInvite.parse(
            "spiral://pair?v=1&host=192.168.1.20&host=fd00::20&port=7878&pin=\(Self.pin)"
                + "&mdns=Studio-Mac.local&secret=\(Self.secret)")
        let addresses = code.addresses
        XCTAssertEqual(addresses.hosts, ["192.168.1.20", "fd00::20"])
        XCTAssertEqual(addresses.port, 7878)
        XCTAssertEqual(base64url(addresses.pin), Self.pin)
        XCTAssertEqual(addresses.localName, "Studio-Mac.local")
        XCTAssertEqual(code.secret, Data(0..<32))
    }

    func testTrimsAndIgnoresUnknownKeys() throws {
        let code = try PairingInvite.parse(
            " SPIRAL://pair?v=1&host=10.0.0.5&port=47474&pin=\(Self.pin)&extra=1&secret=\(Self.secret)\n")
        XCTAssertEqual(code.addresses, HostAddresses(
            hosts: ["10.0.0.5"], port: 47474, pin: Data(base64Encoded: base64Std(Self.pin))!, localName: nil))
    }

    func testRefusesMalformedCodes() {
        let base = "spiral://pair?v=1&host=10.0.0.5&port=7878&pin=\(Self.pin)&secret=\(Self.secret)"
        let cases: [(String, CodeError)] = [
            ("https://example.com", .notACode),
            ("spiral://other?v=1", .notACode),
            ("spiral://reconnect?v=1&host=10.0.0.5&port=7878&pin=\(Self.pin)", .notACode),
            ("spiral://pair?host=10.0.0.5", .missing("v")),
            ("spiral://pair?v=2&host=nonsense", .unsupportedVersion),
            ("spiral://pair?v=x", .invalid("v")),
            (base + "&secret=\(Self.secret)", .duplicate("secret")),
            (base.replacingOccurrences(of: Self.secret, with: "abc"), .invalid("secret")),
            ("spiral://pair?v=1&host=10.0.0.5&port=7878&pin=\(Self.pin)", .missing("secret")),
            (base + "&pin=\(Self.pin)", .duplicate("pin")),
            (base + "&host=0.0.0.0", .invalid("host")),
            (base + "&host=224.0.0.1", .invalid("host")),
            (base + "&host=fe80::1%25en0", .invalid("host")),
            (base + "&host=010.0.0.1", .invalid("host")),
            (base + "&host=example.com", .invalid("host")),
            (base.replacingOccurrences(of: "port=7878", with: "port=0"), .invalid("port")),
            (base.replacingOccurrences(of: "port=7878", with: "port=+80"), .invalid("port")),
            (base.replacingOccurrences(of: "pin=\(Self.pin)", with: "pin=abc"), .invalid("pin")),
            (base.replacingOccurrences(of: "pin=\(Self.pin)", with: "pin=\(Self.pin.dropLast())Z"), .invalid("pin")),
            (base + "&mdns=Studio Mac.local", .invalid("mdns")),
            (base + "&mdns=studio.example", .invalid("mdns")),
            (base + "&novalue", .invalid("part")),
            (base.replacingOccurrences(of: "host=10.0.0.5&", with: ""), .missing("host")),
            (base + String(repeating: "&host=10.0.0.1", count: 8), .tooManyHosts),
        ]
        for (text, expected) in cases {
            XCTAssertThrowsError(try PairingInvite.parse(text), text) { error in
                XCTAssertEqual(error as? CodeError, expected, text)
            }
        }
    }

    func testAddressesOnlyForTheSavedPin() throws {
        let code = try PairingInvite.parse(
            "spiral://pair?v=1&host=10.0.0.5&port=7878&pin=\(Self.pin)&secret=\(Self.secret)")
        XCTAssertEqual(code.addresses(forSavedPin: code.addresses.pin)?.hosts, ["10.0.0.5"])
        XCTAssertNil(code.addresses(forSavedPin: Data(repeating: 0, count: 32)))
    }

    func testBaseURLBracketsIPv6() {
        XCTAssertEqual(HostClient.baseURL(host: "fd00::20", port: 7878).absoluteString, "https://[fd00::20]:7878")
        XCTAssertEqual(HostClient.baseURL(host: "10.0.0.5", port: 80).absoluteString, "https://10.0.0.5:80")
    }

    func testKeychainRoundTrip() throws {
        let keychain = HostKeychain(account: "test-\(UUID().uuidString)")
        defer { keychain.delete() }
        XCTAssertNil(keychain.load())
        var host = SavedHost(
            addresses: HostAddresses(hosts: ["10.0.0.5"], port: 1, pin: Data(count: 32), localName: nil),
            deviceId: "d", token: "t", hostName: "Mac", libraryId: "l")
        try keychain.save(host)
        XCTAssertEqual(keychain.load(), host)
        host.addresses.hosts = ["10.0.0.6"]
        try keychain.save(host)
        XCTAssertEqual(keychain.load(), host)
        keychain.delete()
        XCTAssertNil(keychain.load())
    }

    func testTheInstallIdIsMadeOnceAndKept() throws {
        let identity = InstallIdentity(account: "test-\(UUID().uuidString)")
        defer { identity.delete() }
        let id = try XCTUnwrap(identity.id())
        // What the host accepts: 1 to 64 letters, digits, '-' or '_'.
        XCTAssertNotNil(id.range(of: "^[A-Za-z0-9_-]{1,64}$", options: .regularExpression))
        XCTAssertEqual(identity.id(), id)
        // Forgetting the host leaves it.
        HostKeychain(account: "test-\(UUID().uuidString)").delete()
        XCTAssertEqual(identity.id(), id)
        // Only deleting it makes a new one.
        identity.delete()
        XCTAssertNotEqual(identity.id(), id)
    }

    func testKeychainServiceFollowsTheBundleId() {
        // The tests run inside the app, so this is the app's bundle id.
        XCTAssertEqual(HostKeychain().service, "com.spiralpowered.music.host")
    }
}

private func base64Std(_ url: String) -> String {
    url.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/") + "="
}

final class PairRefusedTests: XCTestCase {
    func testReadsEachReason() {
        let cases: [(String, PairRefusedReason)] = [
            (#"{"error":"pairing was not approved","reason":"declined"}"#, .declined),
            (#"{"error":"pairing was not approved","reason":"timed_out"}"#, .timedOut),
            (#"{"error":"pairing was not approved","reason":"window_closed"}"#, .windowClosed),
            (#"{"error":"pairing was not approved","reason":"contested"}"#, .contested),
            (#"{"error":"pairing was not approved","reason":"something_new"}"#, .unknown),
            (#"{"error":"pairing was not approved"}"#, .unknown),
            ("not json", .unknown),
        ]
        for (body, reason) in cases {
            XCTAssertEqual(PairRefusedReason.from(body: Data(body.utf8)), reason, body)
        }
    }
}
