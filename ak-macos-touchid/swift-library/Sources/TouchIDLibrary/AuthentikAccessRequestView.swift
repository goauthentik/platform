import SwiftUI

// MARK: - Model

struct AccessRequestModel {
    /// The question, e.g. "Allow SSH sign-in?".
    var title: String = "Allow access?"
    /// Who wants what, below the title.
    var message: String = ""
    var requestingApp: String = ""
    var appIcon: Image? = nil
    var badgeIcon: Image? = nil
    /// authentik server the account is on.
    var authentikHost: String = ""
    var username: String = ""
    /// Name of the agent profile.
    var profileName: String = ""
    /// Shown by the system password dialog.
    var reason: String = ""
    /// Command line of what the user ran, e.g. `git push`.
    var command: String = ""
    var caller: CallerInfo? = nil
    /// What the requester reported, e.g. the host and command of a remote sudo.
    var details: [RequestDetail] = []
    /// A caveat below the details, e.g. what approving covers beyond this request.
    var note: String = ""

    var initials: String {
        let s = String(username.prefix(2)).uppercased()
        return s.isEmpty ? "?" : s
    }
}

/// `ak_platform_authz::AuthDetail`, decoded from the JSON the agent sends.
struct RequestDetail: Decodable, Hashable {
    var label: String
    var value: String
}

// MARK: - View

/// An authentik access request: who is asking, for what, and with which account.
struct AuthentikAccessRequestView: View {
    var request = AccessRequestModel()
    var authz: LocalAuthenticationView?
    /// Touch ID waits for the panel to get focus.
    var needsClick = false
    var onDeny: () -> Void = {}
    var onUsePassword: () -> Void = {}

    @State private var showChain = false

    private let authentikOrange = Color(hex: 0xFD4B2D)
    private let groupFill = Color(nsColor: .controlBackgroundColor)
    private let separator = Color.primary.opacity(0.1)

    var body: some View {
        VStack(spacing: 0) {
            header
            Rectangle().fill(separator).frame(height: 0.5)
            intro
            warnings
            details
            noteView
            footer
        }
        .frame(width: 440)
        .modifier(CardBackground(fallback: Color(nsColor: .windowBackgroundColor)))
    }

    // MARK: Header

    /// Says plainly that this is authentik asking, not the app or the system.
    private var header: some View {
        HStack(spacing: 8) {
            if let badge = request.badgeIcon {
                badge
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .frame(width: 20, height: 20)
            }
            Text("authentik")
                .fontWeight(.bold)
            Text("Access request")
                .foregroundStyle(.secondary)
            Spacer(minLength: 8)
            if !request.authentikHost.isEmpty {
                Text(request.authentikHost)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .font(.system(size: 13))
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
    }

    // MARK: Intro

    private var intro: some View {
        HStack(alignment: .top, spacing: 14) {
            applicationIcon
            VStack(alignment: .leading, spacing: 4) {
                Text(request.title)
                    .font(.system(size: 15, weight: .semibold))
                Text(request.message)
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
        .padding(.bottom, 14)
    }

    @ViewBuilder
    private var applicationIcon: some View {
        if let icon = request.appIcon {
            icon
                .resizable()
                .aspectRatio(contentMode: .fit)
                .frame(width: 52, height: 52)
        } else {
            Image(systemName: "app.dashed")
                .font(.system(size: 40, weight: .light))
                .foregroundStyle(.secondary)
                .frame(width: 52, height: 52)
        }
    }

    // MARK: Warnings

    @ViewBuilder
    private var warnings: some View {
        if let caller = request.caller, !caller.warnings.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(caller.warnings, id: \.self) { warning in
                    Label(warning, systemImage: "exclamationmark.triangle.fill")
                        .font(.system(size: 12))
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 20)
            .padding(.bottom, 12)
        }
    }

    // MARK: Details

    private var details: some View {
        // A grid sizes the label column to its widest label.
        Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 0) {
            GridRow {
                label("Application")
                HStack(spacing: 8) {
                    Text(request.caller?.app?.name ?? request.requestingApp)
                        .lineLimit(1)
                    if let process = request.caller?.appProcess {
                        TrustBadge(badge: .of(process.signature))
                    }
                }
            }
            ForEach(request.details, id: \.self) { detail in
                divider
                GridRow(alignment: .firstTextBaseline) {
                    label(detail.label)
                    monospaced(detail.value)
                }
            }
            if !request.command.isEmpty {
                divider
                GridRow(alignment: .firstTextBaseline) {
                    label("Command")
                    monospaced(request.command)
                }
            }
            if let agent = request.caller?.aiAgent {
                divider
                GridRow {
                    label("AI agent")
                    HStack(spacing: 8) {
                        Label(agent.name, systemImage: "sparkles")
                            .labelStyle(AgentLabelStyle())
                            .help(agent.session.map { "Session \($0)" } ?? agent.name)
                        // Something named like the agent, but not signed by its vendor.
                        if agent.vendorSigned == false {
                            TrustBadge(badge: SignatureBadge(
                                label: "Not signed by its vendor",
                                level: .warning,
                                detail: "\(agent.name) is signed by its vendor, this process isn't"
                            ))
                        }
                    }
                }
            }
            if !request.username.isEmpty {
                divider
                GridRow {
                    label("authentik user")
                    HStack(spacing: 8) {
                        ZStack {
                            Circle().fill(authentikOrange)
                            Text(request.initials)
                                .font(.system(size: 8.5, weight: .bold))
                                .foregroundStyle(.white)
                        }
                        .frame(width: 20, height: 20)
                        .accessibilityHidden(true)
                        Text(request.username)
                            .lineLimit(1)
                        if !request.profileName.isEmpty {
                            Text(request.profileName)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                }
            }
            if let caller = request.caller, !caller.chain.isEmpty {
                divider
                GridRow {
                    label("Started by")
                    Button {
                        showChain.toggle()
                    } label: {
                        HStack(spacing: 8) {
                            Text(caller.chain.reversed().map(\.name).joined(separator: " › "))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(.secondary)
                        }
                        .frame(minHeight: 36)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .focusEffectDisabled()
                    .accessibilityHint("Shows every process between the app and the request")
                    .popover(isPresented: $showChain, arrowEdge: .trailing) {
                        ProcessChainView(chain: caller.chain)
                    }
                }
            }
        }
        .font(.system(size: 12.5))
        .padding(.horizontal, 12)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(groupFill)
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(separator, lineWidth: 0.5)
                )
        )
        .padding(.horizontal, 20)
    }

    // MARK: Note

    @ViewBuilder
    private var noteView: some View {
        if !request.note.isEmpty {
            Label(request.note, systemImage: "info.circle")
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 20)
                .padding(.top, 10)
        }
    }

    /// A row separator; outside a `GridRow` it spans both columns.
    private var divider: some View {
        Rectangle().fill(separator).frame(height: 0.5)
    }

    /// Wraps rather than hides the middle of long values; the label stays on the first line.
    private func monospaced(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 11.5, design: .monospaced))
            .lineLimit(6)
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
            .help(text)
            .padding(.vertical, 10)
    }

    private func label(_ text: String) -> some View {
        Text(text)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .frame(minHeight: 36)
    }

    // MARK: Footer

    private var footer: some View {
        HStack(spacing: 8) {
            Button("Deny", action: onDeny)
                .keyboardShortcut(.cancelAction)
            Button("Use Password…", action: onUsePassword)

            Spacer(minLength: 12)

            Group {
                if needsClick {
                    Text("Click here to\nuse Touch ID")
                } else {
                    Text("Touch ID\n\(Text("to allow").foregroundStyle(.secondary))")
                }
            }
            .font(.system(size: 12))
            .multilineTextAlignment(.trailing)

            authz
                .frame(width: LocalAuthenticationView.size, height: LocalAuthenticationView.size)
        }
        .controlSize(.large)
        .padding(20)
    }
}

// MARK: - Helpers

/// An orange icon before the text, so a request from an AI agent stands out.
private struct AgentLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 5) {
            configuration.icon.foregroundStyle(.orange)
            configuration.title
        }
    }
}

/// Liquid Glass on macOS 26+, the solid card before that.
private struct CardBackground: ViewModifier {
    let fallback: Color

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        if #available(macOS 26, *) {
            content.glassEffect(.regular, in: shape)
        } else {
            content
                .background(
                    shape.fill(fallback)
                        .overlay(shape.strokeBorder(Color.primary.opacity(0.18), lineWidth: 0.5))
                )
                .shadow(color: .black.opacity(0.30), radius: 25, x: 0, y: 22)
        }
    }
}

extension Color {
    init(hex: UInt, alpha: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255,
            opacity: alpha
        )
    }
}

// MARK: - Preview

#Preview {
    AuthentikAccessRequestView(
        request: AccessRequestModel(
            title: "Allow access to sudo on prod-db-01?",
            message: "Terminal wants your authentik account to approve sudo on prod-db-01.",
            requestingApp: "Terminal",
            authentikHost: "auth.example.com",
            username: "jdoe",
            profileName: "work",
            command: "ssh prod-db-01.example.com",
            details: [
                RequestDetail(label: "Host", value: "prod-db-01"),
                RequestDetail(label: "Host user", value: "jdoe"),
                RequestDetail(label: "Host command", value: "sudo systemctl restart postgresql"),
            ],
            note: "Allowing this approves sudo on prod-db-01, not just this command: further commands may run without asking again."
        ),
        authz: nil
    )
    .padding(48)
}
