import AgentCore
import SwiftUI

private enum Filter: String, CaseIterable {
    case all = "All"
    case allowed = "Allowed"
    case denied = "Denied"

    func matches(_ authorization: Authorization) -> Bool {
        switch self {
        case .all: true
        case .allowed: authorization.outcome == .allowed
        case .denied: authorization.outcome != .allowed
        }
    }
}

struct AuthorizationsPage: View {
    @Environment(AgentModel.self) private var model
    @State private var filter = Filter.all
    @State private var search = ""
    @State private var selection: Authorization.ID?
    @State private var showsDetails = false

    var body: some View {
        content
            .navigationSubtitle("Requests to use your account since the agent started")
            .searchable(text: $search, prompt: "App or target")
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Picker("Show", selection: $filter) {
                        ForEach(Filter.allCases, id: \.self) { filter in
                            Text(filter.rawValue)
                        }
                    }
                    .pickerStyle(.segmented)
                }
                ToolbarItem {
                    Button("Show Details", systemImage: "sidebar.trailing") {
                        showsDetails.toggle()
                    }
                }
            }
            .inspector(isPresented: $showsDetails) {
                AuthorizationDetails(
                    authorization: model.authorizations.first { $0.id == selection }
                )
                .inspectorColumnWidth(min: 260, ideal: 300, max: 440)
            }
            .onChange(of: selection) { old, new in
                if old == nil, new != nil {
                    showsDetails = true
                }
            }
            .onAppear { model.refreshAuthorizations() }
    }

    private var rows: [Authorization] {
        model.authorizations.filter {
            filter.matches($0)
                && (search.isEmpty || $0.name.localizedCaseInsensitiveContains(search)
                    || $0.target.localizedCaseInsensitiveContains(search))
        }
    }

    @ViewBuilder private var content: some View {
        if model.profilesLoaded, model.active == nil, !model.showsMockData {
            ContentUnavailableView {
                Label("Connect to authentik", systemImage: "checkmark.shield")
            } description: {
                Text(
                    """
                    Set up a profile to sign in to your authentik instance. Apps on this Mac can \
                    then request access to your account, and every request shows up here.
                    """)
            } actions: {
                Button("Add Profile…") {
                    model.signIn = SignIn(kind: .add)
                }
                .buttonStyle(.borderedProminent)
            }
        } else if model.authorizations.isEmpty {
            ContentUnavailableView(
                "No Authorizations Yet", systemImage: "checkmark.shield",
                description: Text(
                    "When an app on this Mac asks to use your account, it shows up here."))
        } else if rows.isEmpty {
            if search.isEmpty {
                ContentUnavailableView(
                    "No \(filter.rawValue) Requests",
                    systemImage: "line.3.horizontal.decrease.circle")
            } else {
                ContentUnavailableView.search(text: search)
            }
        } else {
            table
        }
    }

    private var table: some View {
        Table(rows, selection: $selection) {
            TableColumn("Requested By") { row in
                HStack(spacing: 8) {
                    OutcomeIcon(authorization: row)
                    AppIcon(authorization: row, size: 24)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(row.name)
                        Text(verbatim: "PID \(row.pid)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 3)
            }
            .width(min: 150, ideal: 180)
            TableColumn("Request") { row in
                VStack(alignment: .leading, spacing: 0) {
                    Text(row.action)
                    Text(row.target)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .help(row.target)
                }
            }
            .width(min: 120, ideal: 170)
            if model.showsMockData || model.profiles.count > 1 {
                TableColumn("Profile", value: \.profile)
                    .width(min: 60, ideal: 80)
            }
            TableColumn("Decision", value: \.decision)
                .width(min: 100, ideal: 100)
            TableColumn("Time") { row in
                Text(row.time)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .help(row.timeFull)
            }
            .width(min: 60, ideal: 70)
        }
    }
}

extension Authorization: Identifiable {}

private struct OutcomeIcon: View {
    let authorization: Authorization

    var body: some View {
        Group {
            switch authorization.outcome {
            case .allowed:
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
            case .denied:
                Image(systemName: "xmark.circle.fill").foregroundStyle(.red)
            case .failed:
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
            }
        }
        .imageScale(.large)
        .help(authorization.outcomeLabel)
        .accessibilityLabel(authorization.outcomeLabel)
    }
}

private struct AppIcon: View {
    let authorization: Authorization
    let size: CGFloat

    var body: some View {
        Group {
            if case .data(let bytes) = authorization.icon, let image = NSImage(data: bytes) {
                Image(nsImage: image)
                    .resizable()
            } else {
                // What macOS shows for command line tools.
                Image(nsImage: NSWorkspace.shared.icon(for: .unixExecutable))
                    .resizable()
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

private struct AuthorizationDetails: View {
    let authorization: Authorization?

    var body: some View {
        if let authorization {
            Form {
                Section {
                    HStack(spacing: 10) {
                        AppIcon(authorization: authorization, size: 40)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(authorization.name).font(.headline)
                            Text(authorization.timeFull)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    if !authorization.badges.isEmpty {
                        HStack {
                            ForEach(authorization.badges, id: \.self) { badge in
                                BadgeView(badge)
                            }
                        }
                    }
                    ForEach(authorization.notices, id: \.self) { notice in
                        Label(notice, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                    }
                    if let agent = authorization.aiAgent {
                        Label(agent, systemImage: "sparkles")
                    }
                }
                Section("Request") {
                    LabeledContent("Result") {
                        Text("\(authorization.outcomeLabel) · \(authorization.decision)")
                    }
                    LabeledContent("Action", value: authorization.action)
                    LabeledContent("Target", value: authorization.target)
                    LabeledContent("Profile", value: authorization.profile)
                    ForEach(authorization.request, id: \.self) { fact in
                        LabeledContent(fact.label, value: fact.value)
                    }
                }
                Section("Requested By") {
                    if authorization.chain.isEmpty {
                        Text("No details about the caller.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(Array(authorization.chain.enumerated()), id: \.offset) { _, process in
                        ProcessView(process: process)
                    }
                    if let app = authorization.app {
                        Text(app)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .formStyle(.grouped)
            .textSelection(.enabled)
        } else {
            ContentUnavailableView("No Selection", systemImage: "cursorarrow.click")
        }
    }
}

private struct ProcessView: View {
    let process: CallerProcess

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(process.name).fontWeight(.medium)
                Spacer()
                if let signature = process.signature {
                    BadgeView(signature)
                }
            }
            Text(process.meta)
                .font(.caption)
                .foregroundStyle(.secondary)
            if let signer = process.signer {
                Text(signer)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Text(process.command)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
        }
    }
}
