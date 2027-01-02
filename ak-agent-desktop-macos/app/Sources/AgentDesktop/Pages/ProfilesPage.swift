import AgentCore
import SwiftUI

struct ProfilesPage: View {
    @Environment(AgentModel.self) private var model
    @State private var deleting: String?
    @State private var error: String?

    var body: some View {
        Group {
            if model.profilesLoaded, model.profiles.isEmpty {
                ContentUnavailableView {
                    Label("No Profiles", systemImage: "person.crop.circle")
                } description: {
                    Text("Add a profile to connect this Mac to your authentik account.")
                } actions: {
                    Button("Add Profile…") {
                        model.signIn = SignIn(kind: .add)
                    }
                    .buttonStyle(.borderedProminent)
                }
            } else {
                Form {
                    if let error {
                        ErrorLabel(error)
                    }
                    ForEach(model.profiles, id: \.name) { profile in
                        section(profile)
                    }
                }
                .formStyle(.grouped)
            }
        }
        .navigationSubtitle("Apps use the active profile")
        .toolbar {
            Button("Add Profile", systemImage: "plus") {
                model.signIn = SignIn(kind: .add)
            }
        }
        .confirmationDialog(
            "Delete profile “\(deleting ?? "")”?",
            isPresented: Binding {
                deleting != nil
            } set: { shown in
                if !shown { deleting = nil }
            },
            presenting: deleting
        ) { name in
            Button("Delete", role: .destructive) {
                run { try await model.delete(name) }
            }
        } message: { _ in
            Text("Its tokens and keys are removed from this Mac.")
        }
    }

    private func section(_ profile: Profile) -> some View {
        Section {
            HStack(spacing: 12) {
                AvatarView(avatar: profile.avatar, size: 44)
                VStack(alignment: .leading, spacing: 3) {
                    HStack {
                        Text(profile.name).font(.title3.weight(.semibold))
                        if profile.name == model.activeProfile {
                            BadgeView(Badge(label: "Active", tone: .primary, help: ""))
                        }
                    }
                    Text(profile.account).foregroundStyle(.secondary)
                }
                Spacer()
                if profile.name != model.activeProfile {
                    Button("Make Active") {
                        run { try await model.activate(profile.name) }
                    }
                }
                Menu {
                    Button("Sign In Again…") {
                        model.signIn = SignIn(kind: .reauth(profile.name))
                    }
                    if let url = URL(string: profile.authentikUrl) {
                        Link("Open authentik", destination: url)
                    }
                    Divider()
                    Button("Delete…", role: .destructive) {
                        deleting = profile.name
                    }
                } label: {
                    Label("Actions for \(profile.name)", systemImage: "ellipsis")
                        .labelStyle(.iconOnly)
                }
                .menuIndicator(.hidden)
                .fixedSize()
            }
            .padding(.vertical, 4)
            LabeledContent("Session") { BadgeView(profile.status) }
            LabeledContent("Server", value: profile.authentikUrl)
            LabeledContent("Session key", value: profile.sessionKey)
                .help("Whether tokens are bound to a key on this Mac (DPoP)")
            LabeledContent("Last renewed", value: profile.lastRenewed)
            LabeledContent("Next renewal", value: profile.nextRenewal)
        }
    }

    private func run(_ action: @escaping () async throws -> Void) {
        Task {
            do {
                error = nil
                try await action()
            } catch {
                self.error = error.message
            }
        }
    }
}

/// Adds a profile, or signs in to an existing one again.
struct SignInSheet: View {
    let kind: SignIn.Kind
    @Environment(AgentModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var url = isDebugBuild() ? "http://localhost:9000" : ""
    @State private var name = "default"
    @State private var clientID = "authentik-cli"
    @State private var appSlug = "authentik-cli"
    @State private var showsAdvanced = false
    @State private var busy = false
    @State private var verificationURL: URL?
    @State private var error: String?

    var body: some View {
        Form {
            switch kind {
            case .add:
                Section {
                    TextField(
                        "authentik URL", text: $url, prompt: Text("https://authentik.company"))
                    TextField("Profile name", text: $name)
                } header: {
                    Text("Add Profile")
                }
                Section("Advanced", isExpanded: $showsAdvanced) {
                    TextField("Client ID", text: $clientID)
                    TextField("Application slug", text: $appSlug)
                }
            case .reauth(let name):
                Section("Sign In Again") {
                    Text("Sign in to profile “\(name)” again in your browser to continue.")
                }
            }
            if busy {
                Section {
                    HStack {
                        ProgressView().controlSize(.small)
                        Text("Waiting for you to sign in…")
                    }
                    if let verificationURL {
                        HStack(spacing: 4) {
                            Text("If your browser didn’t open,")
                            Link("open this link", destination: verificationURL)
                        }
                        .foregroundStyle(.secondary)
                    }
                }
            }
            if let error {
                ErrorLabel(error)
            }
        }
        .formStyle(.grouped)
        .disabled(busy && verificationURL == nil)
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { dismiss() }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Continue") { signIn() }
                    .disabled(busy)
            }
        }
        .task {
            // Nothing to fill in, so go straight to the browser.
            if case .reauth = kind {
                signIn()
            }
        }
    }

    private func signIn() {
        busy = true
        error = nil
        let listener = BrowserSignIn { url in
            Task { @MainActor in
                verificationURL = url
                openURL(url)
            }
        }
        Task {
            do {
                switch kind {
                case .add:
                    try await model.core.addProfile(
                        profile: NewProfile(
                            name: name, authentikUrl: url, clientId: clientID, appSlug: appSlug),
                        listener: listener)
                case .reauth(let name):
                    try await model.core.reauthProfile(name: name, listener: listener)
                }
                await model.reload()
                dismiss()
            } catch {
                self.error = error.message
            }
            busy = false
            verificationURL = nil
        }
    }
}
