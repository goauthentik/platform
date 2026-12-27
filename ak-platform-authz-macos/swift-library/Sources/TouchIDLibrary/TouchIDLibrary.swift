import AppKit
import Foundation
import LocalAuthentication
import Dispatch
import SwiftUI


public func authenticate_with_touchid(req: AccessRequestFfi) -> Bool {
    let model = accessRequestModel(from: req)
    let semaphore = DispatchSemaphore(value: 0)
    var authResult = false
    let coord = AuthenticationCoordinator()

    // NSWindow and NSApplication.run() must be on the main thread.
    // Dispatch the entire UI coordinator to main; block the calling thread on the semaphore.
    DispatchQueue.main.async {
        coord.showAuthenticationSync(request: model) { success, _ in
            authResult = success
            semaphore.signal()
        }
    }

    let timeout = DispatchTime.now() + .seconds(60)
    if semaphore.wait(timeout: timeout) == .timedOut {
        DispatchQueue.main.async { coord.cancelAuthentication() }
        return false
    }
    return authResult
}

public func is_touchid_available() -> Bool {
    let context = LAContext()
    var error: NSError?
    return context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
}

private func accessRequestModel(from req: AccessRequestFfi) -> AccessRequestModel {
    var model = AccessRequestModel()
    model.title = req.title.toString()
    model.message = req.message.toString()
    model.requestingApp = req.requesting_app.toString()
    model.authentikHost = req.authentik_host.toString()
    model.username = req.username.toString()
    model.profileName = req.profile_name.toString()
    model.reason = req.reason.toString()
    model.command = req.command.toString()
    model.note = req.note.toString()
    let callerJson = req.caller_json.toString()
    if !callerJson.isEmpty {
        model.caller = try? JSONDecoder().decode(CallerInfo.self, from: Data(callerJson.utf8))
    }
    let detailsJson = req.details_json.toString()
    if !detailsJson.isEmpty {
        model.details = (try? JSONDecoder().decode([RequestDetail].self, from: Data(detailsJson.utf8))) ?? []
    }

    // NSWorkspace resolves the icon like Finder does, including asset catalogs.
    let bundlePath = req.app_bundle_path.toString()
    if !bundlePath.isEmpty {
        model.appIcon = Image(nsImage: NSWorkspace.shared.icon(forFile: bundlePath))
    }

    let badgePath = req.badge_icon_path.toString()
    if !badgePath.isEmpty, let nsImage = NSImage(contentsOfFile: badgePath) {
        model.badgeIcon = Image(nsImage: nsImage)
    }

    return model
}
