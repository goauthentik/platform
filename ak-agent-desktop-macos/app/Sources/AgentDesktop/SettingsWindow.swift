import AgentCore
import SwiftUI

/// The settings window, for what applies to all profiles.
struct SettingsWindow: View {
    @Environment(AgentModel.self) private var model
    @State private var error: String?

    var body: some View {
        if let settings = model.settings {
            TabView {
                Tab("General", systemImage: "gearshape") {
                    pane {
                        toggle(settings.updateCheck)
                        toggle(settings.debug)
                    }
                }
                Tab("Prompts", systemImage: "hand.raised") {
                    pane {
                        prompts(settings)
                    }
                }
                Tab("SSH Agent", systemImage: "key") {
                    pane {
                        ssh(settings)
                    }
                }
            }
            .frame(width: 580)
            .scenePadding(.bottom)
            .task { await model.reload() }
        } else {
            ProgressView()
                .frame(width: 580, height: 300)
        }
    }

    private func pane(@ViewBuilder _ content: () -> some View) -> some View {
        Form {
            if let error {
                ErrorLabel(error)
            }
            content()
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func prompts(_ settings: SettingsState) -> some View {
        Section {
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow {
                    Text("Request").gridColumnAlignment(.leading)
                    Text("Allowed")
                    Text("Denied")
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                ForEach(settings.remember, id: \.operation) { row in
                    GridRow {
                        Text(row.label)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        SecondsField(time: row.allow, label: "\(row.label), allowed") {
                            save(.remember(operation: row.operation, answer: .allow, seconds: $0))
                        }
                        SecondsField(time: row.deny, label: "\(row.label), denied") {
                            save(.remember(operation: row.operation, answer: .deny, seconds: $0))
                        }
                    }
                }
            }
        } header: {
            Text("Remember Decisions")
            Text(
                """
                Seconds an answer to a prompt is reused for the same app. Leave empty for the \
                default.
                """)
        }
        Section {
            toggle(settings.customPrompt)
            PromptTest()
        } header: {
            Text("Experimental")
            Text("These features may change or go away in any release.")
        }
    }

    @ViewBuilder private func ssh(_ settings: SettingsState) -> some View {
        Section {
            toggle(settings.serveSsh)
            toggle(settings.agentTunnel)
        }
        FallbackSection(settings: settings, save: save)
        Section {
            toggle(settings.builtinPassthrough)
        }
    }

    private func toggle(_ setting: ToggleSetting) -> some View {
        Toggle(
            isOn: Binding {
                setting.on
            } set: { on in
                save(.toggle(id: setting.id, on: on))
            }
        ) {
            Text(setting.label)
            Text(setting.hint)
            if setting.locked {
                ManagedLabel()
            }
        }
        .disabled(setting.locked)
    }

    private func save(_ change: SettingsChange) {
        Task {
            do {
                try await model.change(change)
                error = nil
            } catch {
                self.error = error.message
            }
        }
    }
}

private struct ManagedLabel: View {
    var body: some View {
        Label("Managed by your administrator", systemImage: "lock.fill")
            .font(.caption)
            .foregroundStyle(.secondary)
    }
}

/// Saves when editing ends, as text fields in macOS settings do.
private struct SecondsField: View {
    let time: RememberTime
    let label: String
    let save: (UInt64?) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .trailing, spacing: 2) {
            TextField(label, text: $text, prompt: Text(verbatim: "\(time.default)"))
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .multilineTextAlignment(.trailing)
                .monospacedDigit()
                .frame(width: 80)
                .focused($focused)
                .onSubmit(commit)
            if let max = time.max {
                Text(verbatim: "At most \(max) s")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .onChange(of: time.value, initial: true) { reset() }
        .onChange(of: focused) {
            if !focused { commit() }
        }
        .onDisappear(perform: commit)
    }

    private func reset() {
        text = time.value.map { "\($0)" } ?? ""
    }

    private func commit() {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        let value = UInt64(trimmed)
        guard trimmed.isEmpty || value != nil else {
            NSSound.beep()
            reset()
            return
        }
        if value != time.value {
            save(value)
        }
    }
}

private struct FallbackSection: View {
    let settings: SettingsState
    let save: (SettingsChange) -> Void
    @Environment(AgentModel.self) private var model
    @State private var socket = ""
    @State private var hosts = ""
    @State private var systemSocket = ""
    @FocusState private var focus: Field?

    private enum Field {
        case socket
        case hosts
    }

    var body: some View {
        Section {
            VStack(alignment: .leading) {
                Text("Fallback agent socket")
                TextField("Fallback agent socket", text: $socket, prompt: Text(systemSocket))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(.callout.monospaced())
                    .focused($focus, equals: .socket)
                    .onSubmit(commit)
                Text(
                    """
                    Hosts not managed by authentik, such as github.com, are forwarded to this \
                    agent. Leave empty to not forward them.
                    """
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            VStack(alignment: .leading) {
                Text("Extra passthrough hosts")
                TextEditor(text: $hosts)
                    .font(.callout.monospaced())
                    .frame(height: 70)
                    .focused($focus, equals: .hosts)
                    .disabled(settings.fallbackSocket.isEmpty)
                    .accessibilityLabel("Extra passthrough hosts")
                Text(
                    """
                    One known_hosts line per host, e.g. the output of \
                    `ssh-keyscan host.example.com`. Needs a fallback agent.
                    """
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            if settings.fallbackLocked {
                ManagedLabel()
            }
        }
        .disabled(settings.fallbackLocked)
        .onChange(of: settings.fallbackSocket, initial: true) { socket = settings.fallbackSocket }
        .onChange(of: settings.fallbackHosts, initial: true) { hosts = settings.fallbackHosts }
        .onChange(of: focus) { commit() }
        .onDisappear(perform: commit)
        .task {
            systemSocket = ((try? await model.core.systemSshAgent()) ?? nil) ?? ""
        }
    }

    private func commit() {
        guard !settings.fallbackLocked else { return }
        if socket != settings.fallbackSocket {
            save(.fallbackSocket(path: socket))
        }
        if hosts != settings.fallbackHosts {
            save(.fallbackHosts(hosts: hosts))
        }
    }
}

private struct PromptTest: View {
    @Environment(AgentModel.self) private var model
    @State private var result: String?
    @State private var running = false

    var body: some View {
        LabeledContent {
            Button("Show Prompt") {
                running = true
                Task {
                    do {
                        result = try await model.core.testPrompt() ? "Approved" : "Denied"
                    } catch {
                        result = error.message
                    }
                    running = false
                }
            }
            .disabled(running)
        } label: {
            Text("Try the prompt")
            Text(result ?? "Shows it as configured, without granting anything.")
        }
    }
}
