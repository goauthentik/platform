import Foundation
import LocalAuthentication
import UIKit

struct Pending: Hashable {
    let account: Account
    let challenge: Challenge
    /// When the request was opened; the countdown ring starts full here.
    let opened = Date()

    static func == (a: Pending, b: Pending) -> Bool { a.challenge.txId == b.challenge.txId }
    func hash(into h: inout Hasher) { h.combine(challenge.txId) }

    var expires: Date { parseDate(challenge.expiresAt) ?? opened.addingTimeInterval(120) }
    /// The application being signed in to, for result screens and the activity log.
    var app: String { challenge.extra["Application"] ?? challenge.title }
}

/// What the sheet over the app shows.
enum Sheet: Identifiable {
    case request(Pending)
    /// After "No, it's not me": report or just deny.
    case report(Pending)
    case expired

    var id: String {
        switch self {
        case .request(let p): "request.\(p.challenge.txId)"
        case .report(let p): "report.\(p.challenge.txId)"
        case .expired: "expired"
        }
    }
}

/// Django sends microseconds, which `ISO8601DateFormatter` rejects; seconds are precise enough.
func parseDate(_ s: String) -> Date? {
    ISO8601DateFormatter().date(
        from: s.replacingOccurrences(of: #"\.\d+"#, with: "", options: .regularExpression))
}

@MainActor
final class Model: ObservableObject {
    static let shared = Model()

    @Published var accounts = Account.loadAll()
    @Published var activity = ActivityItem.loadAll()
    @Published var sheet: Sheet? {
        didSet { sheetError = nil }
    }
    /// Errors are shown where they happened, never as pop-ups: this one at the top of Accounts…
    @Published var error: String?
    /// …per account, until that account's next successful request…
    @Published var accountErrors: [String: String] = [:]
    /// …and inside the request sheet, above its answers.
    @Published var sheetError: String?
    /// A scanned enrollment waiting for the user to name this device.
    @Published var naming: Enrollment?
    /// iOS only reveals the real device name with a special entitlement, so the user types it.
    @Published var deviceName =
        UserDefaults.standard.string(forKey: "deviceName") ?? UIDevice.current.model
    var pushToken = ""
    /// Firebase Installation ID, sent next to the token for FCM's move from tokens to FIDs.
    var installationID = ""

    /// Runs `work`, turning core errors into UI state. `account` is the one `work` talks to.
    private func run(_ account: Account? = nil, _ work: @escaping () async throws -> Void) {
        Task {
            do {
                try await work()
                if let account { self.accountErrors[account.id] = nil }
            } catch MobileError.Expired {
                self.sheet = .expired
            } catch MobileError.Removed {
                if let account { self.markRemoved(account) }
                self.sheet = nil
            } catch LAError.userCancel, LAError.appCancel, LAError.systemCancel {
                // Face ID dismissed: leave the request open to answer again.
            } catch {
                Log.add("Error: \(error)")
                if self.sheet != nil {
                    self.sheetError = describe(error)
                } else if let account {
                    self.accountErrors[account.id] = describe(error)
                } else {
                    self.error = describe(error)
                }
            }
        }
    }

    /// Handles `authentik://enroll?...`, from the in-app scanner or the Camera app; asks for a device name next.
    func addAccount(uri: String) {
        // The signing key needs user presence, which iOS can't check without a passcode.
        guard LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else {
            error =
                "Set a passcode on this iPhone first. authentik keeps this account's key in the Secure Enclave, which needs one."
            return
        }
        do {
            naming = try parseEnrollment(uri: uri)
            error = nil
        } catch {
            self.error = describe(error)
        }
    }

    /// Enrolls the scanned code under the name the user picked.
    func finishEnrollment() {
        guard let enrollment = naming else { return }
        naming = nil
        let name =
            deviceName.trimmingCharacters(in: .whitespaces).isEmpty
            ? UIDevice.current.model : deviceName
        UserDefaults.standard.set(name, forKey: "deviceName")
        run {
            let keys = generateEncryptionKey()
            let uid = UIDevice.current.identifierForVendor?.uuidString ?? enrollment.deviceUuid
            let request = EnrollmentRequest(
                deviceUid: uid,
                info: Self.deviceInfo(name: name),
                signingKey: try SigningKey.create(device: enrollment.deviceUuid),
                encryptionKey: keys.publicKey.base64EncodedString(),
                firebaseKey: self.pushToken,
                firebaseInstallationId: self.installationID
            )
            let enrolled = try await enroll(enrollment: enrollment, request: request)
            Keychain.set(keys.privateKey, for: "enc.\(enrollment.deviceUuid)")
            let account = Account(
                instanceURL: enrollment.instanceUrl,
                deviceUUID: enrollment.deviceUuid,
                token: enrolled.token,
                username: enrolled.username,
                brandTitle: enrolled.brandTitle,
                brandIcon: enrolled.brandIcon,
                added: Date(),
                deviceName: name,
                agentToken: enrolled.agentToken,
                deviceUID: uid
            )
            self.accounts = self.accounts.filter { $0.id != account.id } + [account]
            Account.saveAll(self.accounts)
        }
    }

    private static func deviceInfo(name: String) -> DeviceInfo {
        let device = UIDevice.current
        return DeviceInfo(
            platform: .ios,
            osVersion: device.systemVersion,
            model: device.model,
            hostname: name,
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""
        )
    }

    /// Reports this phone's facts for accounts that are also endpoint devices. Failures only go to
    /// the log: sign-in requests work without them.
    private func reportFacts(_ account: Account) async {
        guard let agentToken = account.agentToken, let uid = account.deviceUID else { return }
        do {
            try await checkIn(
                instanceUrl: account.instanceURL,
                agentToken: agentToken,
                deviceUid: uid,
                info: Self.deviceInfo(name: account.deviceName ?? UIDevice.current.model),
                screenLock: LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil)
            )
        } catch {
            Log.add("Check-in with \(account.host) failed: \(error)")
        }
    }

    /// Forgets the account and its keys on this phone. The instance keeps the device until it's deleted there.
    func remove(_ account: Account) {
        SigningKey.delete(device: account.deviceUUID)
        Keychain.delete("enc.\(account.deviceUUID)")
        accounts.removeAll { $0.id == account.id }
        Account.saveAll(accounts)
        // A re-added account is a new device; it starts with a clean history.
        ActivityItem.removeAll(device: account.deviceUUID)
        reloadActivity()
    }

    private func markRemoved(_ account: Account) {
        Log.add("Device \(account.deviceUUID.prefix(8)) was removed in authentik")
        accounts = accounts.map {
            var a = $0
            if a.id == account.id { a.removed = true }
            return a
        }
        Account.saveAll(accounts)
    }

    /// Asks every account for requests still waiting, for pushes that never arrived, and opens the
    /// newest. Also notices devices deleted in authentik.
    func refresh() async {
        for account in accounts where account.removed != true {
            do {
                let pending = try await device(account).pending()
                accountErrors[account.id] = nil
                if sheet == nil, let first = pending.first {
                    sheet = .request(Pending(account: account, challenge: first))
                }
                await reportFacts(account)
            } catch MobileError.Removed {
                markRemoved(account)
            } catch {
                Log.add("Checking \(account.host) failed: \(error)")
                accountErrors[account.id] = describe(error)
            }
        }
    }

    func pushTokenChanged(_ token: String, installationID: String) {
        pushToken = token
        self.installationID = installationID
        for account in accounts {
            run(account) {
                try await self.device(account).setNotificationKey(
                    firebaseKey: token, firebaseInstallationId: installationID)
            }
        }
    }

    func reloadActivity() { activity = ActivityItem.loadAll() }

    /// Opened from a notification. `answer` is the lock screen action, if one was picked.
    func open(txId: String, deviceUUID: String, answer: Bool? = nil) {
        guard let account = accounts.first(where: { $0.deviceUUID == deviceUUID }) else { return }
        run(account) {
            let challenge = try await self.device(account).challenge(txId: txId)
            let pending = Pending(account: account, challenge: challenge)
            switch answer {
            case false: self.sheet = .report(pending)
            // A plain yes only works without number matching; otherwise the user still has to pick.
            case true where challenge.numberChoices.isEmpty && !challenge.numberInput:
                self.decide(pending, .accept)
            default: self.sheet = .request(pending)
            }
        }
    }

    func decide(_ pending: Pending, _ decision: Decision, number: UInt32? = nil) {
        run(pending.account) {
            let body = decisionBody(
                challenge: pending.challenge, decision: decision, number: number)
            let reason =
                switch decision {
                case .accept: "Approve sign-in to \(pending.app)"
                case .deny: "Cancel sign-in to \(pending.app)"
                case .report: "Report sign-in to \(pending.app)"
                }
            let sig = try await SigningKey.sign(
                body, device: pending.account.deviceUUID, reason: reason)
            try await self.device(pending.account).respond(body: body, signature: sig)
            let kind: ActivityItem.Kind =
                switch decision {
                case .accept: .approved
                case .deny: .denied
                case .report: .reported
                }
            ActivityItem.append(
                ActivityItem(
                    deviceUUID: pending.account.deviceUUID, kind: kind, title: pending.app,
                    detail: pending.location
                ))
            self.reloadActivity()
            // No result screen to dismiss: close and confirm with a haptic.
            if decision == .accept {
                UINotificationFeedbackGenerator().notificationOccurred(.success)
            }
            self.sheet = nil
        }
    }

    private func device(_ account: Account) throws -> Device {
        try Device(
            instanceUrl: account.instanceURL, deviceUuid: account.deviceUUID, token: account.token)
    }
}

extension Pending {
    /// "Berlin, DE", or the IP when there's no location.
    var location: String {
        let geo = challenge.geo
        let place = [geo?.city, geo?.country].compactMap { $0 }.joined(separator: ", ")
        return place.isEmpty ? (challenge.clientIp ?? "Unknown location") : place
    }
}

/// Short, user-facing text for an error; the details go to the diagnostics log.
func describe(_ error: Error) -> String {
    switch error {
    case MobileError.Http: "Couldn't reach the server. Check your connection and try again."
    case MobileError.Invalid(let message): message
    case let error as SigningKey.Failure: "Couldn't use this iPhone's key: \(error)"
    default: error.localizedDescription
    }
}
