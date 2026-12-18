import Foundation

#if os(iOS)
    import Sentry
#endif

/// Error reporting for the iOS container app and SSO extension. macOS's PSSO extension reports
/// through Bridge's `Sentry`; the macOS container app doesn't report, since linking Sentry there
/// clashes with Bridge's copy.
enum Telemetry {
    static func setup() {
        #if os(iOS)
            SentrySDK.start { options in
                // Same project as the rest of authentik-platform (ak-meta, ee/psso, browser-ext).
                options.dsn =
                    "https://c83cdbb55c9bd568ecfa275932b6de17@o4504163616882688.ingest.us.sentry.io/4509208005312512"
                options.sendDefaultPii = false
                options.releaseName = "ak-platform-ee-psso-ios@\(version)"
                #if DEBUG
                    options.environment = "development"
                #endif
            }
        #endif
    }

    static var version: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev"
    }
}

/// Diagnostics shown in the app's Settings, written by the app and the SSO extension through
/// their shared app group. No secrets: never log tokens or full URLs with query strings.
enum Log {
    struct Entry: Codable, Hashable {
        var date = Date()
        let message: String
    }

    private static let key = "log"
    private static var defaults: UserDefaults? { Sysd.sharedGroup.flatMap(UserDefaults.init) }

    // ponytail: whole list rewritten on each add, capped at 200; the extension and the app can
    // race and drop an entry, which is fine for diagnostics.
    static func add(_ message: String) {
        guard
            let data = try? JSONEncoder().encode(
                Array(([Entry(message: message)] + all()).prefix(200)))
        else { return }
        defaults?.set(data, forKey: key)
    }

    static func all() -> [Entry] {
        guard let data = defaults?.data(forKey: key) else { return [] }
        return (try? JSONDecoder().decode([Entry].self, from: data)) ?? []
    }

    static func clear() { defaults?.removeObject(forKey: key) }
}

/// Short, user-facing text for an error; the details go to the diagnostics log.
func describe(_ error: Error) -> String {
    switch error {
    case SysdError.Http: "Couldn't reach authentik. Check your connection and try again."
    case SysdError.Invalid(let message): message
    case SysdError.NotEnrolled: "This device isn't enrolled with authentik."
    case SysdError.Keyring(let message): "Couldn't use this device's keychain: \(message)"
    default: error.localizedDescription
    }
}
