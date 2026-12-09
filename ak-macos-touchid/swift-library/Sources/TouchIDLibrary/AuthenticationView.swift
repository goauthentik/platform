import LocalAuthentication
import LocalAuthenticationEmbeddedUI
import SwiftUI

/// Prompt state the coordinator changes while the panel is up.
final class PromptState: ObservableObject {
    /// Touch ID hasn't started because the panel didn't get keyboard focus.
    @Published var needsClick = false
}

struct AuthenticationView: View {
    var request: AccessRequestModel
    let context: LAContext
    @ObservedObject var state: PromptState
    let onDeny: () -> Void
    let onUsePassword: () -> Void

    var body: some View {
        AuthentikAccessRequestView(
            request: request,
            authz: LocalAuthenticationView(context: context),
            needsClick: state.needsClick,
            onDeny: onDeny,
            onUsePassword: onUsePassword,
        )
    }
}

struct LocalAuthenticationView: NSViewRepresentable {
    var context: LAContext

    // LAAuthenticationView only comes in fixed sizes (16/32/64/128pt); scaling or
    // clipping it makes LocalAuthentication cancel the evaluation.
    static let controlSize: NSControl.ControlSize = .small
    static let size: CGFloat = 32

    func makeNSView(context: Context) -> LAAuthenticationView {
        LAAuthenticationView(context: self.context, controlSize: Self.controlSize)
    }

    func updateNSView(_ nsView: LAAuthenticationView, context: Context) {}
}

#Preview {
    AuthenticationView(
        request: AccessRequestModel(
            title: "Allow SSH sign-in?",
            message: "Terminal wants to use your authentik account to sign in to an SSH host.",
            requestingApp: "Terminal",
            authentikHost: "auth.example.com",
            username: "jdoe",
            profileName: "work"
        ),
        context: LAContext(),
        state: PromptState(),
        onDeny: {},
        onUsePassword: {}
    )
}
