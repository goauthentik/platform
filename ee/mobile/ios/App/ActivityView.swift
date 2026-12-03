import SwiftUI

struct ActivityView: View {
    @EnvironmentObject var model: Model

    var body: some View {
        let today = model.activity.filter { Calendar.current.isDateInToday($0.date) }
        let earlier = model.activity.filter { !Calendar.current.isDateInToday($0.date) }
        NavigationStack {
            List {
                ListTitle(title: "Activity")
                if !today.isEmpty {
                    Section("Today") { ForEach(today) { ActivityRow(item: $0) } }
                }
                if !earlier.isEmpty {
                    Section("Earlier") { ForEach(earlier) { ActivityRow(item: $0) } }
                }
            }
            .overlay {
                if model.activity.isEmpty {
                    ContentUnavailableView(
                        "No Activity",
                        systemImage: "bell",
                        description: Text(
                            "Sign-in requests you answer and notifications from your organisations show up here."
                        )
                    )
                }
            }
            .brandBar("Activity")
            .toolbar { LogoToolbar() }
            // The notification extension appends while the app is in the background.
            .refreshable { model.reloadActivity() }
            .onAppear { model.reloadActivity() }
        }
    }
}

struct ActivityRow: View {
    @EnvironmentObject var model: Model
    let item: ActivityItem

    private var headline: String {
        switch item.kind {
        case .approved: "Signed in to \(item.title)"
        case .denied: "Denied sign-in to \(item.title)"
        case .reported: "Reported sign-in to \(item.title)"
        case .notification: item.title
        }
    }

    private var badge: (String, Color)? {
        switch item.kind {
        case .approved: ("checkmark.circle.fill", .green)
        case .denied: ("xmark.circle.fill", .gray)
        case .reported: ("exclamationmark.circle.fill", .red)
        case .notification: nil
        }
    }

    var body: some View {
        let account = model.accounts.first { $0.deviceUUID == item.deviceUUID }
        HStack(spacing: 12) {
            OrgIcon(account: account, size: 36)
                .overlay(alignment: .bottomTrailing) {
                    if let (symbol, color) = badge {
                        Image(systemName: symbol)
                            .font(.system(size: 16))
                            .foregroundStyle(.white, color)
                            .background(Circle().fill(.background).padding(-2))
                            .offset(x: 5, y: 5)
                    }
                }
            VStack(alignment: .leading, spacing: 1) {
                Text(headline)
                Text([account?.name, item.detail].compactMap { $0 }.joined(separator: " · "))
                    .font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer()
            Text(
                item.date.formatted(
                    Calendar.current.isDateInToday(item.date)
                        ? .dateTime.hour().minute() : .dateTime.weekday()
                )
            )
            .font(.subheadline).foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }
}
