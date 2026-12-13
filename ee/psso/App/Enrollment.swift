#if os(iOS)
    import Foundation
    import Observation
    import UIKit

    /// Enrolls this device with authentik from the MDM managed app configuration (the same `URL`
    /// and `RegistrationToken` keys ak-sysd reads on macOS) and stores the device token for the
    /// SSO extension.
    @MainActor
    @Observable
    final class Enrollment {
        private(set) var status = "Checking enrollment…"

        /// The authentik instance this device is enrolled with.
        var authentikURL: URL? {
            _ = self.status  // re-evaluated whenever enrollment changes
            return DeviceCredentials.load().flatMap { URL(string: $0.authentikURL) }
        }

        func run() async {
            let managed = UserDefaults.standard.dictionary(
                forKey: "com.apple.configuration.managed")
            guard let url = managed?["URL"] as? String,
                let registrationToken = managed?["RegistrationToken"] as? String
            else {
                self.status =
                    DeviceCredentials.load().map { "Enrolled with \($0.authentikURL)" }
                    ?? "No managed configuration"
                return
            }
            if let existing = DeviceCredentials.load(), existing.authentikURL == url {
                self.status = "Enrolled with \(url)"
                return
            }
            await self.register(url: url, registrationToken: registrationToken)
        }

        /// Enrolls with `url`, replacing any existing enrollment.
        func register(url: String, registrationToken: String) async {
            let identifier = UIDevice.current.identifierForVendor?.uuidString ?? UUID().uuidString
            do {
                let token = try await enroll(
                    authentikUrl: url, registrationToken: registrationToken,
                    deviceIdentifier: identifier, deviceName: UIDevice.current.name)
                try DeviceCredentials(
                    authentikURL: url, deviceIdentifier: identifier, deviceToken: token
                ).save()
                self.status = "Enrolled with \(url)"
            } catch {
                self.status = "Enrollment failed: \(error.localizedDescription)"
            }
        }
    }
#endif
