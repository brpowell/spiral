import Foundation
import Network

/// Where a host is and the key it must present: what a pairing invite and a
/// reconnect code share. Mirrors `ReconnectCode` in `libs/sync/src/pairing.rs`.
struct HostAddresses: Equatable, Codable {
    /// IP addresses to try, in order.
    var hosts: [String]
    var port: UInt16
    /// SHA-256 of the host key's SubjectPublicKeyInfo.
    var pin: Data
    /// The host's `.local` name. A hint, like `hosts`.
    var localName: String?
}

/// A scanned or pasted code: `spiral://pair?...` or `spiral://reconnect?...`.
/// Parsed by the same rules as `ScannedCode::parse` in `libs/sync`.
enum ScannedCode: Equatable {
    case pair(HostAddresses, secret: Data)
    case reconnect(HostAddresses)

    static let pairingVersion = "1"
    static let maxHosts = 8

    var addresses: HostAddresses {
        switch self {
        case .pair(let addresses, _), .reconnect(let addresses): addresses
        }
    }

    /// The code's addresses if its pin is the one saved at pairing, the rule of
    /// `ScannedCode::addresses_for`. A fresh invite counts too; its secret is ignored.
    func addresses(forSavedPin pin: Data) -> HostAddresses? {
        addresses.pin == pin ? addresses : nil
    }

    static func parse(_ text: String) throws -> ScannedCode {
        let uri = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let schemeEnd = uri.range(of: "://"),
              uri[..<schemeEnd.lowerBound].lowercased() == "spiral"
        else { throw CodeError.notACode }
        let rest = uri[schemeEnd.upperBound...]
        let isPair: Bool
        let query: Substring
        if rest.hasPrefix("pair?") {
            isPair = true
            query = rest.dropFirst("pair?".count)
        } else if rest.hasPrefix("reconnect?") {
            isPair = false
            query = rest.dropFirst("reconnect?".count)
        } else {
            throw CodeError.notACode
        }

        var version: Substring?
        var hosts: [Substring] = []
        var port: Substring?
        var pin: Substring?
        var mdns: Substring?
        var secret: Substring?
        func once(_ slot: inout Substring?, _ key: String, _ value: Substring) throws {
            if slot != nil { throw CodeError.duplicate(key) }
            slot = value
        }
        for part in query.split(separator: "&", omittingEmptySubsequences: false) {
            guard let eq = part.firstIndex(of: "=") else { throw CodeError.invalid("part") }
            let key = part[..<eq]
            let value = part[part.index(after: eq)...]
            switch key {
            case "v": try once(&version, "v", value)
            case "host": hosts.append(value)
            case "port": try once(&port, "port", value)
            case "pin": try once(&pin, "pin", value)
            case "mdns": try once(&mdns, "mdns", value)
            case "secret": try once(&secret, "secret", value)
            default: break // Unknown keys are ignored.
            }
        }

        // The version first: a newer host may have changed everything else.
        guard let version else { throw CodeError.missing("v") }
        if version != pairingVersion {
            throw isDecimal(version) ? CodeError.unsupportedVersion : CodeError.invalid("v")
        }

        if hosts.isEmpty { throw CodeError.missing("host") }
        if hosts.count > maxHosts { throw CodeError.tooManyHosts }
        let ips = try hosts.map { host in
            guard let ip = canonicalIP(host) else { throw CodeError.invalid("host") }
            return ip
        }
        guard let port else { throw CodeError.missing("port") }
        guard isDecimal(port), let portNumber = UInt16(port), portNumber != 0 else {
            throw CodeError.invalid("port")
        }
        guard let pin else { throw CodeError.missing("pin") }
        guard let pinBytes = decode32(pin) else { throw CodeError.invalid("pin") }
        var localName: String?
        if let mdns {
            guard isLocalName(mdns) else { throw CodeError.invalid("mdns") }
            localName = String(mdns)
        }
        let addresses = HostAddresses(hosts: ips, port: portNumber, pin: pinBytes, localName: localName)

        if isPair {
            guard let secret else { throw CodeError.missing("secret") }
            guard let secretBytes = decode32(secret) else { throw CodeError.invalid("secret") }
            return .pair(addresses, secret: secretBytes)
        }
        if secret != nil { throw CodeError.unexpected("secret") }
        return .reconnect(addresses)
    }
}

enum CodeError: Error, Equatable, LocalizedError {
    case notACode
    case unsupportedVersion
    case missing(String)
    case duplicate(String)
    case invalid(String)
    case unexpected(String)
    case tooManyHosts

    /// The same wording as `InviteError`'s `Display`.
    var errorDescription: String? {
        switch self {
        case .notACode: "not a Spiral code"
        case .unsupportedVersion: "this code needs a newer version of Spiral"
        case .missing(let key): "code has no \(key)"
        case .duplicate(let key): "code has more than one \(key)"
        case .invalid(let key): "code has a malformed \(key)"
        case .unexpected(let key): "code must not have a \(key)"
        case .tooManyHosts: "code lists more than \(ScannedCode.maxHosts) addresses"
        }
    }
}

private func isDecimal(_ text: Substring) -> Bool {
    !text.isEmpty && text.allSatisfy { $0.isASCII && $0.isNumber }
}

/// An IPv4 or IPv6 address, not unspecified or multicast, without a zone.
private func canonicalIP(_ text: Substring) -> String? {
    let text = String(text)
    if text.contains("%") { return nil }
    if text.contains(":") {
        guard let ip = IPv6Address(text), ip != .any, !ip.isMulticast else { return nil }
        return text
    }
    // Dotted quad only, as Rust's `Ipv4Addr::from_str` reads it.
    let octets = text.split(separator: ".", omittingEmptySubsequences: false)
    guard octets.count == 4,
          octets.allSatisfy({ isDecimal($0) && $0.count <= 3 && ($0.count == 1 || $0.first != "0") }),
          let ip = IPv4Address(text), ip != .any, !ip.isMulticast
    else { return nil }
    return text
}

/// 32 bytes as 43 characters of unpadded base64url, canonical only.
func decode32(_ text: Substring) -> Data? {
    guard text.count == 43,
          text.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
    else { return nil }
    let standard = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/") + "="
    guard let data = Data(base64Encoded: standard), data.count == 32,
          base64url(data) == text
    else { return nil }
    return data
}

func base64url(_ data: Data) -> String {
    data.base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

private func isDNSLabel(_ label: Substring) -> Bool {
    (1...63).contains(label.utf8.count)
        && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        && label.first != "-" && label.last != "-"
}

private func isLocalName(_ name: Substring) -> Bool {
    let suffix = ".local"
    guard name.count > suffix.count else { return false }
    let label = name.dropLast(suffix.count)
    return name.suffix(suffix.count).lowercased() == suffix && isDNSLabel(label)
}
