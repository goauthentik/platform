import AgentCore
import AppKit
import Observation
import SwiftUI

/// What the add profile and sign in again sheet does.
struct SignIn: Identifiable {
    enum Kind: Equatable {
        case add
        case reauth(String)
    }

    let id = UUID()
    let kind: Kind
}

/// What the app shows, kept up to date from the agent.
@Observable
final class AgentModel {
    static let appName = isDebugBuild() ? "authentik Agent (Dev)" : "authentik Agent"

    let core: AgentCore

    var page = Page.authorizations
    var signIn: SignIn?
    private(set) var profiles: [Profile] = []
    private(set) var activeProfile = ""
    private(set) var profilesLoaded = false
    private(set) var avatar: Avatar?
    private(set) var settings: SettingsState?
    private(set) var ssh: Ssh?
    private(set) var versions: Versions?
    private(set) var authorizations: [Authorization] = []
    private(set) var showsMockData = false

    /// SwiftUI only hands these out inside views, see `StatusIcon`.
    @ObservationIgnored var openMainWindow: (() -> Void)?
    @ObservationIgnored var openSettingsWindow: (() -> Void)?

    var active: Profile? { profiles.first { $0.name == activeProfile } }

    var pages: [Page] {
        var pages: [Page] = [.authorizations, .profiles, .ssh, .mcp, .domains]
        if settings?.debug.on == true {
            pages.append(.diagnostics)
        }
        return pages
    }

    init(core: AgentCore) {
        self.core = core
    }

    func start() {
        core.start(
            listener: AgentEvents { [weak self] in
                Task { @MainActor in await self?.reload() }
            })
        Task { await reload() }
    }

    /// Brings the window to the front, on `page` if there is one.
    func show(_ page: Page?) {
        // Only in the Dock and app switcher while there's a window, see `AppDelegate`. It has to be
        // there before activating, or the window opens behind other apps.
        NSApp.setActivationPolicy(.regular)
        if page == .settings {
            openSettingsWindow?()
        } else {
            if let page {
                self.page = page
            }
            openMainWindow?()
        }
        NSApp.activate()
    }

    func reload() async {
        if let settings = try? await core.settings() {
            self.settings = settings
            if !pages.contains(page) {
                page = .authorizations
            }
        }
        if let loaded = try? await core.profiles() {
            if loaded.active != activeProfile {
                avatar = nil
            }
            profiles = loaded.profiles
            activeProfile = loaded.active
            profilesLoaded = true
        }
        await refreshSsh()
        if active != nil {
            avatar = (try? await core.avatar(profile: activeProfile)) ?? nil
        }
    }

    func refreshSsh() async {
        ssh = try? await core.ssh()
    }

    func refreshVersions() async {
        versions = try? await core.versions()
    }

    func refreshAuthorizations() {
        if !showsMockData {
            authorizations = core.authorizations()
        }
    }

    func showMockData() {
        showsMockData = true
        authorizations = mockAuthorizations()
    }

    func change(_ change: SettingsChange) async throws {
        settings = try await core.changeSettings(change: change)
        await refreshSsh()
        if !pages.contains(page) {
            page = .authorizations
        }
    }

    func activate(_ profile: String) async throws {
        try await core.activateProfile(name: profile)
        await reload()
    }

    func delete(_ profile: String) async throws {
        try await core.deleteProfile(name: profile)
        await reload()
    }
}

extension Error {
    /// The agent's message for the user, without the error type around it.
    var message: String {
        if case .Failed(let message) = self as? AgentError {
            return message
        }
        return localizedDescription
    }
}

extension Page {
    var title: String {
        switch self {
        case .authorizations: "Authorizations"
        case .profiles: "Profiles"
        case .ssh: "SSH Agent"
        case .mcp: "MCP"
        case .domains: "Domain"
        case .settings: "Settings"
        case .diagnostics: "Diagnostics"
        }
    }

    var symbol: String {
        switch self {
        case .authorizations: "checkmark.shield"
        case .profiles: "person.crop.circle"
        case .ssh: "key"
        case .mcp: "sparkles"
        case .domains: "building.2"
        case .settings: "gearshape"
        case .diagnostics: "stethoscope"
        }
    }
}
