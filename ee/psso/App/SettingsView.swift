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
                    HealthChecks(instances: enrollment.instances)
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

    /// Whether each enrolled instance answers and agrees with this device's clock, as the desktop
    /// agent's Diagnostics page checks its domains.
    private struct HealthChecks: View {
        let instances: [Enrollment.Instance]
        @State private var results: [String: HealthCheck] = [:]

        var body: some View {
            Section {
                if instances.isEmpty {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Not enrolled")
                            Text(
                                "No authentik instance yet. The app enrolls once the MDM delivers its managed app configuration; see the log below."
                            )
                            .font(.caption).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                    }
                }
                ForEach(instances) { instance in
                    if let check = results[instance.id] {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(check.title)
                                Text(check.detail).font(.caption).foregroundStyle(.secondary)
                            }
                        } icon: {
                            Image(
                                systemName: check.ok
                                    ? "checkmark.circle.fill" : "xmark.octagon.fill"
                            )
                            .foregroundStyle(check.ok ? .green : .red)
                        }
                        .textSelection(.enabled)
                    } else {
                        LabeledContent(instance.host) { ProgressView() }
                    }
                }
            } header: {
                Text("Checks")
            }
            .task(id: instances) {
                results = [:]
                await withTaskGroup(of: (String, HealthCheck).self) { group in
                    for instance in instances {
                        let (id, url, host) = (instance.id, instance.url, instance.host)
                        group.addTask { (id, await HealthCheck.run(url: url, host: host)) }
                    }
                    for await (id, check) in group { results[id] = check }
                }
            }
        }
    }

    struct HealthCheck: Sendable {
        /// Tokens are checked against the local clock, so more drift than this breaks sign-in.
        static let maxClockSkew: TimeInterval = 60

        let ok: Bool
        let title: String
        let detail: String

        static func run(url instanceURL: URL, host: String) async -> HealthCheck {
            let url = instanceURL.appending(path: "-/health/live/")
            do {
                let (_, response) = try await URLSession.shared.data(from: url)
                guard let http = response as? HTTPURLResponse else {
                    throw URLError(.badServerResponse)
                }
                guard (200..<300).contains(http.statusCode) else {
                    let check = HealthCheck(
                        ok: false, title: "\(host) is unhealthy",
                        detail: "authentik answered with status \(http.statusCode).")
                    Log.add("Health check of \(host): status \(http.statusCode)")
                    return check
                }
                guard let date = http.value(forHTTPHeaderField: "Date").flatMap(parseHTTPDate)
                else {
                    return HealthCheck(
                        ok: true, title: "\(host) is reachable", detail: "Clock skew unknown")
                }
                let skew = Int(Date().timeIntervalSince(date).rounded())
                if abs(Double(skew)) > maxClockSkew {
                    Log.add("Clock is \(skew)s off from \(host)")
                    return HealthCheck(
                        ok: false, title: "Clock is off from \(host)",
                        detail:
                            "This device's clock is \(skew)s off from authentik, more than \(Int(maxClockSkew))s, so sign-in fails. Turn on Set Automatically in Settings > General > Date & Time."
                    )
                }
                return HealthCheck(
                    ok: true, title: "\(host) is reachable", detail: "Clock skew \(skew)s")
            } catch {
                Log.add("Health check of \(host) failed: \(error)")
                return HealthCheck(
                    ok: false, title: "Can't reach \(host)", detail: error.localizedDescription)
            }
        }

        /// The HTTP `Date` header, e.g. `Fri, 18 Dec 2026 14:19:27 GMT`.
        private static func parseHTTPDate(_ value: String) -> Date? {
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.timeZone = TimeZone(identifier: "GMT")
            formatter.dateFormat = "EEE, dd MMM yyyy HH:mm:ss zzz"
            return formatter.date(from: value)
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
