import SwiftUI
import UserNotifications

struct SettingsView: View {
    @EnvironmentObject var model: Model
    @State private var log = Log.all()
    @State private var notifications: UNNotificationSettings?

    var body: some View {
        NavigationStack {
            List {
                ListTitle(title: "Settings")
                Section {
                    LabeledContent(
                        "Version",
                        value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String
                            ?? "")
                }
                Section {
                    LabeledContent("Permission", value: permission)
                    LabeledContent(
                        "Time Sensitive",
                        value: notifications?.timeSensitiveSetting == .enabled ? "On" : "Off")
                    LabeledContent(
                        "Push Token", value: model.pushToken.isEmpty ? "Missing" : "Registered")
                    Button("Send Test Notification") { Task { await sendTest() } }
                    if notifications?.authorizationStatus == .denied {
                        Button("Open Notification Settings") {
                            if let url = URL(
                                string: UIApplication.openNotificationSettingsURLString)
                            {
                                UIApplication.shared.open(url)
                            }
                        }
                    }
                } header: {
                    Text("Notifications")
                } footer: {
                    Text(
                        "The test arrives after 5 seconds, so you can lock your phone first. It's local, so it checks permissions and alert style, not delivery through the push gateway."
                    )
                }
                Section {
                    if log.isEmpty {
                        Text("Nothing logged yet.").foregroundStyle(.secondary)
                    }
                    ForEach(log, id: \.self) { entry in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(entry.message).font(.footnote.monospaced())
                            Text(entry.date.formatted(date: .abbreviated, time: .standard))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        .textSelection(.enabled)
                    }
                } header: {
                    Text("Diagnostics")
                } footer: {
                    Text("Push delivery and errors, newest first. Contains no keys or tokens.")
                }
                if !log.isEmpty {
                    Section {
                        ShareLink(
                            "Share Log",
                            item: log.map { "\($0.date.ISO8601Format()) \($0.message)" }.joined(
                                separator: "\n"))
                        Button("Clear Log", role: .destructive) {
                            Log.clear()
                            log = []
                        }
                    }
                }
            }
            .brandBar("Settings")
            .toolbar { LogoToolbar() }
            .refreshable { await reload() }
            .task { await reload() }
        }
    }

    private var permission: String {
        switch notifications?.authorizationStatus {
        case .authorized: "Allowed"
        case .denied: "Denied"
        case .provisional, .ephemeral: "Quiet"
        default: "Not Asked"
        }
    }

    private func reload() async {
        log = Log.all()
        notifications = await UNUserNotificationCenter.current().notificationSettings()
    }

    private func sendTest() async {
        let content = UNMutableNotificationContent()
        content.title = "Test Notification"
        content.body = "Notifications from authentik work on this iPhone."
        content.sound = .default
        content.interruptionLevel = .timeSensitive
        let request = UNNotificationRequest(
            identifier: UUID().uuidString, content: content,
            trigger: UNTimeIntervalNotificationTrigger(timeInterval: 5, repeats: false)
        )
        do {
            try await UNUserNotificationCenter.current().add(request)
            Log.add("Test notification scheduled")
        } catch {
            Log.add("Test notification failed: \(error)")
        }
        await reload()
    }
}
