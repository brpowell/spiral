import Foundation
import Security

/// What a paired device keeps about its host.
struct SavedHost: Codable, Equatable {
    var addresses: HostAddresses
    var deviceId: String
    var token: String
    var hostName: String
    var libraryId: String
    /// Made on this phone for each pairing; it names the replica's file. The
    /// host gives the same install the same `deviceId` when it pairs again, so
    /// that can't tell two pairings apart, and a pairing's replica must never
    /// share a path with an earlier one that may still be closing.
    var replicaId: String

    init(
        addresses: HostAddresses, deviceId: String, token: String, hostName: String, libraryId: String,
        replicaId: String = UUID().uuidString
    ) {
        self.addresses = addresses
        self.deviceId = deviceId
        self.token = token
        self.hostName = hostName
        self.libraryId = libraryId
        self.replicaId = replicaId
    }

    private enum CodingKeys: String, CodingKey {
        case addresses, deviceId, token, hostName, libraryId, replicaId
    }

    init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        addresses = try values.decode(HostAddresses.self, forKey: .addresses)
        deviceId = try values.decode(String.self, forKey: .deviceId)
        token = try values.decode(String.self, forKey: .token)
        hostName = try values.decode(String.self, forKey: .hostName)
        libraryId = try values.decode(String.self, forKey: .libraryId)
        // Saved before pairings had their own id: its replica was named by
        // the device id, so keep using that until the next pairing.
        replicaId = try values.decodeIfPresent(String.self, forKey: .replicaId) ?? deviceId
    }
}

/// The saved host, as one generic password item that stays on this device.
struct HostKeychain {
    /// `<bundle id>.host`, so it follows the bundle id.
    var service = (Bundle.main.bundleIdentifier ?? "com.spiralpowered.music") + ".host"
    var account = "paired-host"

    private var query: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account]
    }

    func load() -> SavedHost? {
        var query = query
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data
        else { return nil }
        return try? JSONDecoder().decode(SavedHost.self, from: data)
    }

    func save(_ host: SavedHost) throws {
        let data = try JSONEncoder().encode(host)
        let update: [CFString: Any] = [kSecValueData: data]
        var status = SecItemUpdate(query as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var add = query
            add[kSecValueData] = data
            add[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            status = SecItemAdd(add as CFDictionary, nil)
        }
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }

    func delete() {
        SecItemDelete(query as CFDictionary)
    }
}

/// This install's own id, sent with every pairing so a host can tell this
/// phone pairing again and replace its old pairing instead of listing it
/// twice. Made once and kept in the Keychain, apart from the saved host:
/// forgetting a host keeps it. It stays on this phone (not in backups), so a
/// new phone is a new device. The host only compares it; it proves nothing.
struct InstallIdentity {
    var service = (Bundle.main.bundleIdentifier ?? "com.spiralpowered.music") + ".install"
    var account = "install-id"

    private var query: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account]
    }

    /// The id, made and saved on first use. `nil` only if the Keychain
    /// can't save it: the phone then pairs without one, as new.
    func id() -> String? {
        if let saved = load() { return saved }
        let made = UUID().uuidString.lowercased()
        var add = query
        add[kSecValueData] = Data(made.utf8)
        add[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        switch SecItemAdd(add as CFDictionary, nil) {
        case errSecSuccess: return made
        // Made meanwhile: use that one.
        case errSecDuplicateItem: return load()
        default: return nil
        }
    }

    private func load() -> String? {
        var query = query
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    func delete() {
        SecItemDelete(query as CFDictionary)
    }
}
