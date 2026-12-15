#if os(iOS)
    import Foundation
    import Observation
    import UIKit

    /// Enrolls this device with authentik from the MDM managed app configuration (the same `URL`
    /// and `RegistrationToken` keys ak-sysd reads on macOS) through the in-process sysd, which
    /// keeps the device token in the keychain and checks in while the app runs.
    @MainActor
    @Observable
    final class Enrollment {
        private(set) var status = "Checking enrollment…"
        /// The authentik instance this device is enrolled with.
        private(set) var authentikURL: URL?

        func run() async {
            guard let sysd = Sysd.shared else {
                self.status = "Failed to start sysd"
                return
            }
            let existing = await sysd.authentikUrl()
            let managed = UserDefaults.standard.dictionary(
                forKey: "com.apple.configuration.managed")
            if let url = managed?["URL"] as? String,
                let registrationToken = managed?["RegistrationToken"] as? String,
                existing != url
            {
                await self.register(url: url, registrationToken: registrationToken)
            } else {
                self.update(existing)
            }
            sysd.start()
        }

        /// Enrolls with `url`, replacing any existing enrollment.
        func register(url: String, registrationToken: String) async {
            guard let sysd = Sysd.shared else { return }
            let identifier = UIDevice.current.identifierForVendor?.uuidString ?? UUID().uuidString
            do {
                try await sysd.enroll(
                    authentikUrl: url, registrationToken: registrationToken,
                    deviceIdentifier: identifier, deviceName: UIDevice.current.name)
                self.update(url)
            } catch {
                self.status = "Enrollment failed: \(error.localizedDescription)"
            }
        }

        private func update(_ url: String?) {
            self.authentikURL = url.flatMap { URL(string: $0) }
            self.status = url.map { "Enrolled with \($0)" } ?? "No managed configuration"
        }
    }
#endif
