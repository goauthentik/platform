import Foundation

extension Sysd {
    /// This process's in-process sysd (ak-sysd-core); the app and its SSO extension each have
    /// one and share the enrollment through the keychain app group. Only fails if Rust can't
    /// start its runtime.
    static let shared = try? Sysd(keychainGroup: keychainGroup)

    /// `group.<team>.<prefix>.platform.shared` from the entitlements, derived from the bundle
    /// identifier (`<prefix>.platform` for the app, `<prefix>.platform.psso` for the extension)
    /// so debug builds with their own prefix use their own group.
    private static var keychainGroup: String? {
        guard var id = Bundle.main.bundleIdentifier else { return nil }
        if id.hasSuffix(".psso") { id.removeLast(".psso".count) }
        return "group.232G855Y8N.\(id).shared"
    }
}
