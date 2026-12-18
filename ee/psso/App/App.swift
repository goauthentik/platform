import Combine
import SwiftUI

/// Container for the SSO extensions: embeds PSSO.appex on macOS (enrolled through ak-sysd) and
/// SSOE.appex on iOS, where this app enrolls the device itself.
@main
struct AKApp: App {
    #if os(iOS)
        @State private var enrollment = Enrollment()
        @Environment(\.scenePhase) private var scenePhase
    #endif

    init() {
        Telemetry.setup()
        #if os(iOS)
            // Bar buttons (e.g. Back) sit on the orange bar.
            UINavigationBar.appearance().tintColor = .white
        #endif
    }

    var body: some Scene {
        WindowGroup {
            #if os(iOS)
                TabView {
                    Tab("Device", systemImage: "checkmark.shield") {
                        DeviceView(enrollment: enrollment)
                    }
                    Tab("Settings", systemImage: "gear") {
                        SettingsView(enrollment: enrollment)
                    }
                }
                .task { await enrollment.run() }
                // The MDM can deliver or change the managed app configuration at any time.
                .onReceive(
                    NotificationCenter.default.publisher(for: UserDefaults.didChangeNotification)
                        .filter { ($0.object as? UserDefaults) === UserDefaults.standard }
                ) { _ in
                    Task { await enrollment.applyManagedConfiguration() }
                }
                .onChange(of: scenePhase) { _, phase in
                    if phase == .active {
                        Task { await enrollment.applyManagedConfiguration() }
                    }
                }
            #else
                MacView()
            #endif
        }
    }
}

#if os(macOS)
    /// On macOS ak-sysd enrolls the device; the app only carries the extension.
    private struct MacView: View {
        private let plugins =
            (try? FileManager.default.contentsOfDirectory(
                atPath: Bundle.main.builtInPlugInsPath ?? "")) ?? []

        var body: some View {
            VStack(alignment: .leading, spacing: 8) {
                Image("Logo").resizable().scaledToFit().frame(height: 32)
                Text(Bundle.main.bundleIdentifier ?? "")
                Text("Extensions: \(plugins.isEmpty ? "none" : plugins.joined(separator: ", "))")
                #if DEBUG
                    CheckInData()
                #endif
            }
            .padding()
        }
    }
#endif
