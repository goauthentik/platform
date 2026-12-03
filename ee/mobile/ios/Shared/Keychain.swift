import Foundation
import Security

/// Shared between the app and the Notification Service Extension via the keychain access group.
enum Keychain {
    static let group = "232G855Y8N.io.goauthentik.app"

    private static func query(_ account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "io.goauthentik.app",
            kSecAttrAccount as String: account,
            kSecAttrAccessGroup as String: group,
        ]
    }

    static func set(_ data: Data, for account: String) {
        SecItemDelete(query(account) as CFDictionary)
        var q = query(account)
        q[kSecValueData as String] = data
        // The extension decrypts pushes while the phone is locked.
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(q as CFDictionary, nil)
    }

    static func delete(_ account: String) {
        SecItemDelete(query(account) as CFDictionary)
    }

    static func get(_ account: String) -> Data? {
        var q = query(account)
        q[kSecReturnData as String] = true
        var out: AnyObject?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess else { return nil }
        return out as? Data
    }
}

/// One enrolled instance.
struct Account: Codable, Identifiable, Hashable {
    let instanceURL: String
    let deviceUUID: String
    let token: String
    // Optional so accounts stored before these existed still decode.
    var username: String?
    var brandTitle: String?
    var brandIcon: String?
    var added: Date?
    var deviceName: String?
    /// Set when authentik answered 401: the device was deleted there or its token revoked.
    var removed: Bool?
    /// Agent token for endpoint check-ins; set when the instance registers phones as endpoint devices.
    var agentToken: String?
    /// The device ID sent at enrollment, the endpoint device's serial.
    var deviceUID: String?
    var id: String { deviceUUID }

    var host: String { URL(string: instanceURL)?.host() ?? instanceURL }
    /// The organisation's name, from the instance's brand.
    var name: String { brandTitle ?? host }

    static func loadAll() -> [Account] {
        guard let data = Keychain.get("accounts") else { return [] }
        return (try? JSONDecoder().decode([Account].self, from: data)) ?? []
    }

    static func saveAll(_ accounts: [Account]) {
        guard let data = try? JSONEncoder().encode(accounts) else { return }
        Keychain.set(data, for: "accounts")
    }

    var encryptionKey: Data? { Keychain.get("enc.\(deviceUUID)") }
}

/// One entry of the Activity tab: an answered request or an event notification.
struct ActivityItem: Codable, Identifiable, Hashable {
    enum Kind: String, Codable { case approved, denied, reported, notification }

    var id = UUID()
    let deviceUUID: String
    let kind: Kind
    let title: String
    let detail: String
    var date = Date()

    // ponytail: whole list rewritten on each append, capped at 100; move to a file in an app group if it grows.
    static func loadAll() -> [ActivityItem] {
        guard let data = Keychain.get("activity") else { return [] }
        return (try? JSONDecoder().decode([ActivityItem].self, from: data)) ?? []
    }

    static func removeAll(device: String) {
        let kept = loadAll().filter { $0.deviceUUID != device }
        guard let data = try? JSONEncoder().encode(kept) else { return }
        Keychain.set(data, for: "activity")
    }

    static func append(_ item: ActivityItem) {
        guard let data = try? JSONEncoder().encode(Array(([item] + loadAll()).prefix(100))) else {
            return
        }
        Keychain.set(data, for: "activity")
    }
}

/// Diagnostics shown in Settings, written by the app and the notification extension. No secrets.
enum Log {
    struct Entry: Codable, Hashable {
        var date = Date()
        let message: String
    }

    // ponytail: whole list rewritten on each add, capped at 200; fine for a handful of pushes.
    static func add(_ message: String) {
        guard
            let data = try? JSONEncoder().encode(
                Array(([Entry(message: message)] + all()).prefix(200)))
        else { return }
        Keychain.set(data, for: "log")
    }

    static func all() -> [Entry] {
        guard let data = Keychain.get("log") else { return [] }
        return (try? JSONDecoder().decode([Entry].self, from: data)) ?? []
    }

    static func clear() { Keychain.delete("log") }
}
