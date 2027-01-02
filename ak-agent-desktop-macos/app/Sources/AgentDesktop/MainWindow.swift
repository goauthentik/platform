import AgentCore
import SwiftUI

struct MainWindow: View {
    @Environment(AgentModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            List(model.pages, id: \.self, selection: selection) { page in
                Label(page.title, systemImage: page.symbol)
                    .badge(page == .ssh ? sshBadge : nil)
            }
            .navigationSplitViewColumnWidth(min: 200, ideal: 220, max: 280)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                SidebarFooter()
            }
        } detail: {
            detail
                .safeAreaInset(edge: .top, spacing: 0) {
                    ExpiredSessions()
                }
                .navigationTitle(model.page.title)
        }
        .frame(minWidth: 820, minHeight: 480)
        .sheet(item: $model.signIn) { signIn in
            SignInSheet(kind: signIn.kind)
        }
        .task {
            await model.reload()
            await model.refreshVersions()
        }
        .task {
            // ~/.ssh/config is usually edited elsewhere, so it's checked again regularly.
            while !Task.isCancelled {
                model.refreshAuthorizations()
                await model.refreshSsh()
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }

    private var selection: Binding<Page?> {
        Binding {
            model.page
        } set: { page in
            if let page {
                model.page = page
            }
        }
    }

    private var sshBadge: Text? {
        model.ssh.map { Text($0.status.label).foregroundStyle($0.status.tone.color) }
    }

    @ViewBuilder private var detail: some View {
        switch model.page {
        case .authorizations, .settings: AuthorizationsPage()
        case .profiles: ProfilesPage()
        case .ssh: SshPage()
        case .mcp: McpPage()
        case .domains: DomainPage()
        case .diagnostics: DiagnosticsPage()
        }
    }
}

/// The active account, and versions where there's something to know about them.
private struct SidebarFooter: View {
    @Environment(AgentModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let update = model.versions?.update, let url = URL(string: update.changelogUrl) {
                Link(destination: url) {
                    Label("Version \(update.version) available", systemImage: "arrow.down.circle")
                }
                .font(.callout)
            }
            if let profile = model.active {
                Button {
                    model.page = .profiles
                } label: {
                    HStack(spacing: 8) {
                        AvatarView(avatar: model.avatar ?? profile.avatar, size: 28)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(profile.account)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text(profile.status.label)
                                .font(.caption)
                                .foregroundStyle(profile.status.tone.color)
                        }
                        Spacer(minLength: 0)
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help("Profile \(profile.name)")
            }
            if let versions = model.versions {
                HStack(spacing: 4) {
                    Text("Agent \(versions.agent)")
                    Text("·")
                    if let error = versions.sysdError {
                        Text("System disconnected")
                            .foregroundStyle(.red)
                            .help(error)
                    } else {
                        Text("System \(versions.sysd ?? "?")")
                    }
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct ExpiredSessions: View {
    @Environment(AgentModel.self) private var model

    var body: some View {
        VStack(spacing: 0) {
            ForEach(model.profiles.filter(\.needsReauth), id: \.name) { profile in
                HStack {
                    Label {
                        Text("Your session for profile “\(profile.name)” has expired.")
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.red)
                    }
                    Spacer()
                    Button("Sign In Again…") {
                        model.signIn = SignIn(kind: .reauth(profile.name))
                    }
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 10)
                .background(.red.opacity(0.1))
                Divider()
            }
        }
        // By default it extends into the safe area, painting over the title bar.
        .background(.background, ignoresSafeAreaEdges: [])
    }
}
