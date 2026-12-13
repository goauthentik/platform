import Foundation
import Security

/// This device's enrollment with authentik, shared by the iOS app (which enrolls) and its SSO
/// extension through the first group in `keychain-access-groups`, the default for new items.
struct DeviceCredentials: Codable {
    let authentikURL: String
    /// Sent as the device serial at enrollment; the `iss` of device-signed tokens.
    let deviceIdentifier: String
    let deviceToken: String

    private static let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "io.goauthentik.platform.device",
        kSecAttrAccount as String: "default",
    ]

    static func load() -> DeviceCredentials? {
        var query = Self.query
        query[kSecReturnData as String] = true
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess,
            let data = item as? Data
        else { return nil }
        return try? JSONDecoder().decode(DeviceCredentials.self, from: data)
    }

    func save() throws {
        let data = try JSONEncoder().encode(self)
        SecItemDelete(Self.query as CFDictionary)
        var query = Self.query
        query[kSecValueData as String] = data
        query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }
}
