import AgentCore
import SwiftUI

struct SshPage: View {
    @Environment(AgentModel.self) private var model

    var body: some View {
        Form {
            if let ssh = model.ssh {
                Section {
                    LabeledContent {
                        BadgeView(ssh.status)
                    } label: {
                        Text("Status")
                        Text(ssh.hint)
                    }
                    if let agent = ssh.otherAgent {
                        LabeledContent("Other hosts use") {
                            Text(agent)
                                .font(.callout.monospaced())
                                .textSelection(.enabled)
                        }
                    }
                }
                Section {
                    VStack(alignment: .leading) {
                        Text("Add this to ~/.ssh/config:")
                        SnippetView(ssh.configSnippet)
                    }
                    VStack(alignment: .leading) {
                        Text("Or set it for your current shell:")
                        SnippetView(ssh.shellSnippet)
                    }
                } header: {
                    Text("Use It in SSH")
                }
                if !ssh.profileSockets.isEmpty {
                    Section {
                        ForEach(ssh.profileSockets, id: \.profile) { socket in
                            VStack(alignment: .leading) {
                                Text(socket.profile)
                                SnippetView(socket.snippet)
                            }
                        }
                    } header: {
                        Text("Profile Agents")
                        Text("Always use one profile, regardless of the active one.")
                    }
                }
                Section {
                    LabeledContent {
                        Button("Settings…") { model.show(.settings) }
                    } label: {
                        Text(ssh.fallbackIntro)
                    }
                    if !ssh.hosts.isEmpty {
                        Text(ssh.hostsIntro)
                        ForEach(ssh.hosts, id: \.self) { host in
                            LabeledContent(host.host, value: host.source)
                        }
                    }
                } header: {
                    Text("Fallback Agent")
                }
            }
        }
        .formStyle(.grouped)
        .navigationSubtitle("Signs SSH connections to authentik-managed hosts")
    }
}
