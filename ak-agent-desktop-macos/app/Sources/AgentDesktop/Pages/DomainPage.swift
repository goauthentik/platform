import AgentCore
import SwiftUI

struct DomainPage: View {
    @Environment(AgentModel.self) private var model
    @State private var domain: Domain?
    @State private var loaded = false
    @State private var error: String?
    @State private var joining = false
    @State private var confirmsLeave = false
    @State private var leaving = false

    var body: some View {
        Group {
            if let domain {
                Form {
                    details(domain)
                    if let error {
                        ErrorLabel(error)
                    }
                }
                .formStyle(.grouped)
            } else if let error {
                ContentUnavailableView {
                    Label("Can’t Load the Domain", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(error)
                } actions: {
                    Button("Try Again") {
                        Task { await load() }
                    }
                }
            } else if loaded {
                ContentUnavailableView {
                    Label("Not Joined to a Domain", systemImage: "building.2")
                } description: {
                    Text(
                        "Your authentik administrator can give you an enrollment token for this Mac."
                    )
                } actions: {
                    Button("Join Domain…") { joining = true }
                        .buttonStyle(.borderedProminent)
                }
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationSubtitle("The authentik instance that manages logins to this Mac")
        .task { await load() }
        .sheet(isPresented: $joining) {
            Task { await load() }
        } content: {
            JoinSheet()
        }
        .confirmationDialog(
            "Leave domain “\(domain?.name ?? "")”?", isPresented: $confirmsLeave,
            presenting: domain
        ) { domain in
            Button("Leave", role: .destructive) { leave(domain) }
        } message: { domain in
            Text(
                """
                Users of \(domain.name) won’t be able to log in to this Mac anymore. This asks for \
                an administrator.
                """)
        }
    }

    private func details(_ domain: Domain) -> some View {
        Section {
            HStack(spacing: 12) {
                Image(systemName: "building.2.crop.circle.fill")
                    .font(.system(size: 40))
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 3) {
                    Text(domain.name).font(.title3.weight(.semibold))
                    Text(domain.host).foregroundStyle(.secondary)
                }
                Spacer()
                if leaving {
                    ProgressView().controlSize(.small)
                    Text("Waiting for an administrator…").foregroundStyle(.secondary)
                } else {
                    Button("Leave…", role: .destructive) { confirmsLeave = true }
                        .disabled(domain.managed)
                        .help(domain.managed ? "Managed by your organization" : "")
                }
            }
            .padding(.vertical, 4)
            if let healthy = domain.healthy {
                LabeledContent("Status") {
                    BadgeView(
                        Badge(
                            label: healthy ? "Healthy" : "Unhealthy",
                            tone: healthy ? .success : .danger, help: ""))
                }
            }
            LabeledContent("Server") {
                if let url = URL(string: domain.url) {
                    Link(domain.url, destination: url)
                } else {
                    Text(domain.url)
                }
            }
            LabeledContent("Logins", value: "Users of \(domain.name) can log in to this Mac")
            if domain.managed {
                LabeledContent("Managed", value: "By your organization")
            }
        }
    }

    private func load() async {
        do {
            domain = try await model.core.domain()
            error = nil
        } catch {
            self.error = error.message
        }
        loaded = true
    }

    private func leave(_ domain: Domain) {
        leaving = true
        Task {
            do {
                try await model.core.leaveDomain(name: domain.name)
                await load()
            } catch {
                self.error = error.message
            }
            leaving = false
        }
    }
}

private struct JoinSheet: View {
    @Environment(AgentModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var url = ""
    @State private var token = ""
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        Form {
            Section("Join Domain") {
                TextField("Name", text: $name, prompt: Text("ak"))
                TextField("authentik URL", text: $url, prompt: Text("https://authentik.company"))
                SecureField("Enrollment token", text: $token)
            }
            if busy {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Waiting for an administrator…")
                }
            }
            if let error {
                ErrorLabel(error)
            }
        }
        .formStyle(.grouped)
        .disabled(busy)
        .interactiveDismissDisabled(busy)
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { dismiss() }
                    .disabled(busy)
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Join") { join() }
                    .disabled(busy)
            }
        }
    }

    private func join() {
        busy = true
        error = nil
        Task {
            do {
                try await model.core.joinDomain(name: name, authentikUrl: url, token: token)
                dismiss()
            } catch {
                self.error = error.message
            }
            busy = false
        }
    }
}
