import AgentCore
import SwiftUI

@main
struct AgentDesktopApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    private var model: AgentModel { delegate.model }

    var body: some Scene {
        Window(AgentModel.appName, id: WindowID.main) {
            MainWindow()
                .environment(model)
        }
        // Started in the background at login; the menu bar item and deep links open the window.
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .defaultSize(width: 1080, height: 680)
        .commands {
            AppCommands(model: model)
        }

        Settings {
            SettingsWindow()
                .environment(model)
        }

        MenuBarExtra {
            StatusMenu()
                .environment(model)
        } label: {
            StatusIcon()
                .environment(model)
        }
    }
}

enum WindowID {
    static let main = "main"
}

private struct AppCommands: Commands {
    let model: AgentModel

    var body: some Commands {
        // Other apps rely on the agent, so the usual shortcut only gets it out of the way.
        CommandGroup(replacing: .appTermination) {
            Button("Close to Menu Bar") {
                for window in NSApp.windows where window.styleMask.contains(.titled) {
                    window.close()
                }
            }
            .keyboardShortcut("q")
            Button("Quit \(AgentModel.appName)") {
                NSApp.terminate(nil)
            }
            .keyboardShortcut("q", modifiers: [.command, .option])
        }
        CommandGroup(replacing: .newItem) {
            Button("Add Profile…") {
                model.show(.profiles)
                model.signIn = SignIn(kind: .add)
            }
            .keyboardShortcut("n")
        }
        // There's no help book, so the default item would only show an error.
        CommandGroup(replacing: .help) {}
        SidebarCommands()
        InspectorCommands()
        CommandGroup(before: .sidebar) {
            PageMenuItems(model: model)
            Divider()
        }
        if isDebugBuild() {
            CommandMenu("Debug") {
                Button("Show Mock Authorizations") {
                    model.showMockData()
                    model.show(.authorizations)
                }
            }
        }
    }
}

/// A view, as commands themselves don't follow changes to the model.
private struct PageMenuItems: View {
    let model: AgentModel

    var body: some View {
        ForEach(Array(model.pages.enumerated()), id: \.element) { index, page in
            Button(page.title) {
                model.show(page)
            }
            .keyboardShortcut(KeyEquivalent(Character("\(index + 1)")))
        }
    }
}
