import AgentCore
import UserNotifications

enum NotificationKind: String {
    case reauth
    case sshDenied
}

/// Takes the agent's events, which arrive on its own threads, to the model.
nonisolated final class AgentEvents: AgentListener {
    private let onChange: @Sendable () -> Void

    init(onChange: @escaping @Sendable () -> Void) {
        self.onChange = onChange
    }

    func profilesChanged() {
        onChange()
    }

    func reauthRequired(title: String, body: String) {
        notify(.reauth, title: title, body: body)
    }

    func sshAccessDenied(title: String, body: String) {
        notify(.sshDenied, title: title, body: body)
    }

    private func notify(_ kind: NotificationKind, title: String, body: String) {
        Task {
            let center = UNUserNotificationCenter.current()
            // Asked for with the first notification rather than at login, where it has no context.
            guard (try? await center.requestAuthorization(options: [.alert, .sound])) == true else {
                return
            }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.categoryIdentifier = kind.rawValue
            try? await center.add(
                UNNotificationRequest(
                    identifier: UUID().uuidString, content: content, trigger: nil))
        }
    }
}

/// Opens the page a sign-in continues at.
nonisolated final class BrowserSignIn: SignInListener {
    private let onOpen: @Sendable (URL) -> Void

    init(onOpen: @escaping @Sendable (URL) -> Void) {
        self.onOpen = onOpen
    }

    func openUrl(url: String) {
        if let url = URL(string: url) {
            onOpen(url)
        }
    }
}
