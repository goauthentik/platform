import AgentCore
import AppKit
import UserNotifications

final class AppDelegate: NSObject, NSApplicationDelegate {
    let model: AgentModel

    override init() {
        // Two agents would fight over the same sockets.
        let current = NSRunningApplication.current
        if let id = Bundle.main.bundleIdentifier,
            let other = NSRunningApplication.runningApplications(withBundleIdentifier: id)
                .first(where: { $0.processIdentifier != current.processIdentifier })
        {
            other.activate()
            exit(0)
        }
        do {
            model = AgentModel(core: try AgentCore())
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "\(AgentModel.appName) couldn’t start"
            alert.informativeText = error.message
            alert.runModal()
            exit(1)
        }
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        UNUserNotificationCenter.current().delegate = self
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowWillClose),
            name: NSWindow.willCloseNotification, object: nil)
        model.start()
    }

    func applicationWillTerminate(_ notification: Notification) {
        model.core.shutdown()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        model.show(nil)
        return false
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if let link = parseDeepLink(url: url.absoluteString) {
                model.show(link.page)
            }
        }
    }

    /// Leaves the Dock and app switcher with the last window.
    @objc private func windowWillClose(_ notification: Notification) {
        guard let closing = notification.object as? NSWindow, isAppWindow(closing) else { return }
        let others = NSApp.windows.contains {
            $0 != closing && isAppWindow($0) && ($0.isVisible || $0.isMiniaturized)
        }
        if !others {
            NSApp.setActivationPolicy(.accessory)
        }
    }

    /// Leaves out the menu bar item's window, sheets and panels.
    private func isAppWindow(_ window: NSWindow) -> Bool {
        window.styleMask.contains(.titled) && !(window is NSPanel) && !window.isSheet
    }
}

extension AppDelegate: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let page: Page =
            switch response.notification.request.content.categoryIdentifier {
            case NotificationKind.reauth.rawValue: .profiles
            default: .authorizations
            }
        await model.show(page)
    }
}
