import SwiftUI

/// Container for the SSO extensions: embeds PSSO.appex on macOS (enrolled through ak-sysd) and
/// SSOE.appex on iOS, where this app enrolls the device itself.
@main
struct AKApp: App {
    #if os(iOS)
        @State private var enrollment = Enrollment()
        @State private var browsing = false
    #endif
    private let plugins =
        (try? FileManager.default.contentsOfDirectory(atPath: Bundle.main.builtInPlugInsPath ?? ""))
        ?? []

    var body: some Scene {
        WindowGroup {
            VStack(alignment: .leading, spacing: 8) {
                Text("authentik Platform").font(.headline)
                Text(Bundle.main.bundleIdentifier ?? "")
                Text("Extensions: \(plugins.isEmpty ? "none" : plugins.joined(separator: ", "))")
                #if os(iOS)
                    Text(enrollment.status)
                    if let url = enrollment.authentikURL {
                        // Safari-backed, so the SSO extension handles it like Safari would.
                        Button("Open \(url.host() ?? url.absoluteString)") { browsing = true }
                            .buttonStyle(.borderedProminent)
                            .fullScreenCover(isPresented: $browsing) {
                                SafariView(url: url).ignoresSafeArea()
                            }
                    }
                    #if DEBUG
                        ManualEnrollment(enrollment: enrollment)
                    #endif
                #endif
                #if DEBUG
                    CheckInData()
                #endif
            }
            .padding()
            #if os(iOS)
                .task { await enrollment.run() }
            #endif
        }
    }
}

#if os(iOS) && DEBUG
    /// Development fallback for devices without managed app config.
    private struct ManualEnrollment: View {
        let enrollment: Enrollment
        @State private var url = ""
        @State private var token = ""

        var body: some View {
            Form {
                Section("Manual enrollment (debug)") {
                    TextField("https://authentik.example/", text: $url)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("Enrollment token", text: $token)
                    Button("Enroll") {
                        Task { await enrollment.register(url: url, registrationToken: token) }
                    }
                    .disabled(url.isEmpty || token.isEmpty)
                }
            }
        }
    }
#endif

#if os(iOS)
    import SafariServices

    private struct SafariView: UIViewControllerRepresentable {
        let url: URL

        func makeUIViewController(context: Context) -> SFSafariViewController {
            SFSafariViewController(url: url)
        }

        func updateUIViewController(_ controller: SFSafariViewController, context: Context) {}
    }
#endif

#if DEBUG
    /// The facts the next check-in sends, for debugging what's collected on this device.
    private struct CheckInData: View {
        @State private var facts = "Gathering facts…"

        var body: some View {
            ScrollView {
                Text(facts)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
            }
            .task {
                do {
                    facts = try await Sysd.shared?.facts() ?? "Failed to start sysd"
                } catch {
                    facts = "Gathering facts failed: \(error.localizedDescription)"
                }
            }
        }
    }
#endif
