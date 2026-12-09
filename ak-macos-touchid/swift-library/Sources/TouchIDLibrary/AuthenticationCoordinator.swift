import SwiftUI
import AppKit
import LocalAuthentication

// A non-activating panel can become key without activating the app. Since macOS 14
// activation is cooperative, so activating our (accessory) app to steal focus from
// the frontmost app is not reliable.
private class AuthenticationPanel: NSPanel {
    /// Called for Esc, which denies the request.
    var onCancel: () -> Void = {}

    override var canBecomeKey: Bool { true }

    override func sendEvent(_ event: NSEvent) {
        // Clicking the panel gives it focus, which starts Touch ID if it was waiting for that.
        if event.type == .leftMouseDown, !isKeyWindow {
            makeKey()
        }
        // Esc denies wherever focus is: SwiftUI's cancel shortcut doesn't reliably reach a
        // borderless non-activating panel, and the embedded Touch ID view takes key events.
        if event.type == .keyDown, event.keyCode == 53 {
            onCancel()
            return
        }
        super.sendEvent(event)
    }

    override func cancelOperation(_ sender: Any?) {
        onCancel()
    }
}

public class AuthenticationCoordinator: ObservableObject {
    private var currentWindow: NSWindow?
    private var currentCallback: ((Bool, String?) -> Void)?
    private var passwordContext: LAContext?
    private var context: LAContext?
    private var reason = ""
    private var started = false
    private let state = PromptState()
    private var keyObserver: NSObjectProtocol?

    func showAuthenticationSync(request: AccessRequestModel, callback: @escaping (Bool, String?) -> Void) {
        self.currentCallback = callback
        self.presentAuthenticationWindow(request: request)
    }

    private func presentAuthenticationWindow(request: AccessRequestModel) {
        let context = LAContext()
        self.context = context
        self.reason = request.reason
        let authView = AuthenticationView(
            request: request,
            context: context,
            state: state,
            // Strong capture keeps the coordinator alive while the window is up;
            // the cycle is broken in handleAuthenticationResult().
            onDeny: { self.handleAuthenticationResult(success: false, error: nil) },
            onUsePassword: { self.usePassword() },
        )

        let hostingController = NSHostingController(rootView: authView)

        let window = AuthenticationPanel(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 500),
            // Borderless: a titled window keeps a titlebar safe area and a frame rim
            // around the transparent area outside the rounded card.
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )

        window.onCancel = { self.handleAuthenticationResult(success: false, error: nil) }
        window.center()
        window.contentViewController = hostingController
        window.level = .popUpMenu
        window.isFloatingPanel = true
        window.hidesOnDeactivate = false
        window.becomesKeyOnlyIfNeeded = false
        // Show on the current Space, including over full-screen apps.
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.isOpaque = false
        window.backgroundColor = .clear
        // No window shadow: it (and its rim) is traced from the glass backdrop's
        // rectangle, not the rounded card, leaving square edges at the corners.
        window.hasShadow = false

        window.isMovableByWindowBackground = true

        // Size the window to the SwiftUI content now; otherwise it resizes after
        // being positioned and ends up off-center.
        window.setContentSize(hostingController.view.fittingSize)

        // Center horizontally, a bit above the middle (like NSWindow.center()), on the
        // screen the user is working on (the one with the mouse).
        let mouse = NSEvent.mouseLocation
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(mouse) }) ?? NSScreen.main {
            let sf = screen.visibleFrame
            let wf = window.frame
            window.setFrameOrigin(NSPoint(
                x: sf.midX - wf.width / 2,
                y: sf.midY - wf.height / 2 + sf.height / 6
            ))
        }

        // No runModal: the caller already blocks on a semaphore, and a modal loop
        // inside this main-queue block would stall the main queue (LocalAuthentication's
        // embedded view and the host app both need it) until the prompt closes.
        window.orderFrontRegardless()
        window.makeKey()
        currentWindow = window
        startWhenKey(window)
    }

    /// Touch ID only starts in a key window, and LAAuthenticationView keeps thinking it's
    /// hidden if it missed the window becoming key. So evaluation waits for focus, the
    /// key notification is repeated for the view, and without focus the user is asked
    /// to click.
    private func startWhenKey(_ window: NSWindow) {
        keyObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.didBecomeKeyNotification,
            object: window,
            queue: .main
        ) { [weak self] _ in
            self?.startAuthentication()
        }
        for delay in [0.15, 0.5] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                guard let window = self?.currentWindow, window.isKeyWindow else { return }
                NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { [weak self] in
            guard let self, !self.started, self.currentCallback != nil else { return }
            self.state.needsClick = true
        }
        startAuthentication()
    }

    private func startAuthentication() {
        guard !started, currentWindow?.isKeyWindow == true, let context else { return }
        started = true
        state.needsClick = false
        context.localizedCancelTitle = "Deny"
        context.evaluatePolicy(
            .deviceOwnerAuthenticationWithBiometricsOrCompanion,
            localizedReason: reason.isEmpty ? " " : reason
        ) { ok, err in
            switch (err as? LAError)?.code {
            case nil:
                self.handleAuthenticationResult(success: ok, error: nil)
            // Our own invalidate() in usePassword(); the password prompt reports the result.
            case .appCancel:
                return
            // Touch ID can't be used right now (e.g. lid closed), fall back like the system dialog.
            case .biometryNotAvailable, .biometryNotEnrolled, .biometryLockout, .userFallback:
                self.usePassword()
            default:
                self.handleAuthenticationResult(success: false, error: err?.localizedDescription)
            }
        }
    }

    /// Hands over to the system dialog, which offers the account password (and
    /// Touch ID again). We never see the password ourselves.
    private func usePassword() {
        DispatchQueue.main.async {
            guard self.currentCallback != nil, self.passwordContext == nil else { return }
            self.context?.invalidate()
            let reason = self.reason
            // Our panel sits above normal windows and would cover the system dialog.
            self.currentWindow?.orderOut(nil)
            let context = LAContext()
            self.passwordContext = context
            context.evaluatePolicy(
                .deviceOwnerAuthentication,
                localizedReason: reason.isEmpty ? " " : reason
            ) { success, error in
                self.handleAuthenticationResult(success: success, error: error?.localizedDescription)
            }
        }
    }

    private func handleAuthenticationResult(success: Bool, error: String?) {
        // LAContext replies on a background thread; AppKit needs main.
        DispatchQueue.main.async {
            guard let callback = self.currentCallback else { return }
            self.currentCallback = nil
            callback(success, error)
            self.passwordContext?.invalidate()
            self.passwordContext = nil
            // An authenticated context left open stalls Touch ID in the next prompt.
            self.context?.invalidate()
            self.context = nil
            if let observer = self.keyObserver {
                NotificationCenter.default.removeObserver(observer)
                self.keyObserver = nil
            }
            self.currentWindow?.orderOut(nil)
            self.currentWindow?.contentViewController = nil
            self.currentWindow = nil
        }
    }

    func cancelAuthentication() {
        handleAuthenticationResult(success: false, error: "Authentication cancelled")
    }
}
