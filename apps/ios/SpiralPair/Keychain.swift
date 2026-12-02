import Foundation
import Security

/// What a paired device keeps about its host.
struct SavedHost: Codable, Equatable {
    var addresses: HostAddresses
    var deviceId: String
    var token: String
    var hostName: String
    var libraryId: String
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
