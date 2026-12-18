#if os(iOS)
    import Foundation
    import Observation
    import UIKit

    /// Enrolls this device with the authentik instances in the MDM managed app configuration
    /// through the in-process sysd, which keeps each device token in the keychain and checks in
    /// while the app runs.
    ///
    /// The configuration lists instances as `Instances: [{URL, RegistrationToken}]`; the flat
    /// `URL` and `RegistrationToken` keys ak-sysd reads on macOS still work for a single one.
    @MainActor
    @Observable
    final class Enrollment {
        struct Instance: Identifiable, Hashable {
            let url: URL
            /// Shown on the instance's row and page until its next successful check-in.
            var error: String?
            var lastCheckIn: Date?
            var id: String { url.absoluteString }
            var host: String { url.host() ?? url.absoluteString }
        }

        private(set) var checking = true
        private(set) var instances: [Instance] = []
        /// Errors that belong to no single instance, shown at the top of the Device tab.
        var error: String?

        func run() async {
            guard let sysd = Sysd.shared else {
                self.fail("Failed to start sysd")
                self.checking = false
                return
            }
            await self.reload()
            self.loaded = true
            await self.applyManagedConfiguration()
            self.checking = false
            sysd.start()
        }

        /// Enrolls with instances the managed app configuration adds and drops those it removes.
        /// Runs at launch, and again when the configuration changes or the app comes back to the
        /// foreground: MDMs often deliver it after the app first started.
        func applyManagedConfiguration() async {
            // Before the enrollments are read every managed instance would look new.
            guard Sysd.shared != nil, self.loaded, !self.applying else { return }
            self.applying = true
            defer { self.applying = false }
            let managed = Self.managedInstances()
            self.logManagedConfiguration(managed)
            // Trailing slashes don't make another instance, as in sysd.
            let enrolled = Set(self.instances.map { $0.id.trimmingCharacters(in: ["/"]) })
            for (url, token) in managed where !enrolled.contains(url.trimmingCharacters(in: ["/"]))
            {
                await self.register(url: url, registrationToken: token)
            }
            // The MDM owns the list: drop instances it no longer configures. Without managed
            // config (development devices) manual enrollments stay.
            if !managed.isEmpty {
                let wanted = Set(managed.map { $0.url.trimmingCharacters(in: ["/"]) })
                for instance in self.instances
                where !wanted.contains(instance.id.trimmingCharacters(in: ["/"])) {
                    Log.add("Removing \(instance.host): no longer in managed configuration")
                    await self.remove(instance)
                }
            }
        }

        private var loaded = false
        private var applying = false
        private var lastConfigurationSummary: String?

        /// Notes in the diagnostics log what the managed configuration holds, without tokens,
        /// whenever that changes.
        private func logManagedConfiguration(_ managed: [(url: String, token: String)]) {
            let raw = UserDefaults.standard.dictionary(forKey: Self.managedConfigurationKey)
            let summary: String
            if let raw {
                let hosts = managed.map { URL(string: $0.url)?.host() ?? $0.url }
                summary =
                    hosts.isEmpty
                    ? "Managed configuration has no usable instance (keys: \(raw.keys.sorted().joined(separator: ", ")))"
                    : "Managed configuration lists \(hosts.joined(separator: ", "))"
            } else {
                summary = "No managed configuration from the MDM"
            }
            if summary != self.lastConfigurationSummary {
                Log.add(summary)
                self.lastConfigurationSummary = summary
            }
        }

        /// Enrolls with `url`, replacing an existing enrollment with that instance.
        func register(url: String, registrationToken: String) async {
            guard let sysd = Sysd.shared else { return }
            let identifier = UIDevice.current.identifierForVendor?.uuidString ?? UUID().uuidString
            let host = URL(string: url)?.host() ?? url
            Log.add("Enrolling with \(host)")
            do {
                try await sysd.enroll(
                    authentikUrl: url, registrationToken: registrationToken,
                    deviceIdentifier: identifier, deviceName: UIDevice.current.name)
            } catch {
                self.fail("Enrolling with \(host) failed: \(describe(error))", detail: error)
            }
            await self.reload()
        }

        /// Forgets `instance` on this device; authentik keeps the device until it's deleted there.
        func remove(_ instance: Instance) async {
            do {
                try await Sysd.shared?.unenroll(authentikUrl: instance.id)
            } catch {
                self.fail("Removing \(instance.host) failed: \(describe(error))", detail: error)
            }
            await self.reload()
        }

        /// Checks in with every instance now, on pull to refresh.
        func checkIn() async {
            guard let sysd = Sysd.shared else { return }
            for instance in self.instances {
                var updated = instance
                do {
                    _ = try await sysd.checkIn(authentikUrl: instance.id)
                    updated.lastCheckIn = Date()
                    updated.error = nil
                } catch {
                    Log.add("Check-in with \(instance.host) failed: \(error)")
                    updated.error = describe(error)
                }
                // The list may have changed while checking in.
                self.instances = self.instances.map { $0.id == updated.id ? updated : $0 }
            }
        }

        private func reload() async {
            do {
                let urls = try await Sysd.shared?.authentikUrls() ?? []
                let known = Dictionary(
                    self.instances.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
                self.instances = urls.compactMap { raw in
                    URL(string: raw).map { known[raw] ?? Instance(url: $0) }
                }
            } catch {
                self.fail("Couldn't read enrollments: \(describe(error))", detail: error)
            }
        }

        private func fail(_ message: String, detail: Error? = nil) {
            Log.add(detail.map { "\(message) (\($0))" } ?? message)
            self.error = message
        }

        private static let managedConfigurationKey = "com.apple.configuration.managed"

        /// The `(URL, RegistrationToken)` pairs from the managed app configuration.
        private static func managedInstances() -> [(url: String, token: String)] {
            let managed = UserDefaults.standard.dictionary(forKey: Self.managedConfigurationKey)
            let entries = (managed?["Instances"] as? [[String: Any]] ?? []) + [managed ?? [:]]
            return entries.compactMap { entry in
                guard let url = entry["URL"] as? String,
                    let token = entry["RegistrationToken"] as? String
                else { return nil }
                return (url, token)
            }
        }
    }
#endif
