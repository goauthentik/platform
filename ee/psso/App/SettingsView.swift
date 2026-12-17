import SwiftUI

#if os(iOS)
    /// Version and diagnostics; debug builds also get manual enrollment and the check-in facts.
    struct SettingsView: View {
        let enrollment: Enrollment
        @State private var log = Log.all()

        var body: some View {
            NavigationStack {
                List {
                    Section {
                        LabeledContent("Version", value: Telemetry.version)
                    }
                    #if DEBUG
                        ManualEnrollment(enrollment: enrollment)
                        Section("Debug") {
                            NavigationLink("Check-In Data") { CheckInData() }
                        }
                    #endif
                    Section {
                        if log.isEmpty {
                            Text("Nothing logged yet.").foregroundStyle(.secondary)
                        }
                        ForEach(log, id: \.self) { entry in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.message).font(.footnote.monospaced())
                                Text(entry.date.formatted(date: .abbreviated, time: .standard))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            .textSelection(.enabled)
                        }
                    } header: {
                        Text("Diagnostics")
                    } footer: {
                        Text(
                            "Enrollment and sign-in errors from the app and the SSO extension, newest first. Contains no keys or tokens."
                        )
                    }
                    if !log.isEmpty {
                        Section {
                            ShareLink(
                                "Share Log",
                                item: log.map { "\($0.date.ISO8601Format()) \($0.message)" }
                                    .joined(separator: "\n"))
                            Button("Clear Log", role: .destructive) {
                                Log.clear()
                                log = []
                            }
                        }
                    }
                }
                .brandBar("Settings")
                // The SSO extension appends while the app is in the background.
                .refreshable { log = Log.all() }
                .onAppear { log = Log.all() }
            }
        }
    }

    #if DEBUG
        /// Development fallback for devices without managed app config.
        private struct ManualEnrollment: View {
            let enrollment: Enrollment
            @State private var url = ""
            @State private var token = ""

            var body: some View {
                Section("Manual Enrollment") {
                    TextField("https://authentik.example/", text: $url)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("Enrollment Token", text: $token)
                    Button("Enroll") {
                        Task { await enrollment.register(url: url, registrationToken: token) }
                    }
                    .disabled(url.isEmpty || token.isEmpty)
                }
            }
        }
    #endif
#endif

#if DEBUG
    /// The facts the next check-in sends, for debugging what's collected on this device.
    struct CheckInData: View {
        @State private var facts = "Gathering facts…"

        var body: some View {
            ScrollView {
                Text(facts)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding()
            }
            #if os(iOS)
                .brandBarBackground()
                .navigationTitle("Check-In Data")
            #endif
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
