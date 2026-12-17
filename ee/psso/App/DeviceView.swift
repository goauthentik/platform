#if os(iOS)
    import SafariServices
    import SwiftUI

    /// The authentik instances this device is enrolled with, and a way to open each.
    struct DeviceView: View {
        @Bindable var enrollment: Enrollment

        var body: some View {
            NavigationStack {
                List {
                    if let error = enrollment.error {
                        Section { ErrorRow(message: error) { enrollment.error = nil } }
                    }
                    if !enrollment.instances.isEmpty {
                        Section { EnrolledCard(count: enrollment.instances.count) }
                            .listRowBackground(
                                Color.brand.overlay(alignment: .topTrailing) {
                                    Image("IconWhite").resizable().frame(width: 150, height: 150)
                                        .opacity(0.22).offset(x: 34, y: -26)
                                }
                                .clipped()
                            )
                        Section {
                            ForEach(enrollment.instances) { instance in
                                NavigationLink(value: instance.id) {
                                    InstanceRow(instance: instance)
                                }
                            }
                        } footer: {
                            Text(
                                "Apps and websites that sign in with these organisations use this device's enrollment automatically."
                            )
                        }
                    }
                }
                .overlay { placeholder }
                .brandLogoBar("Device")
                .refreshable { await enrollment.checkIn() }
                .navigationDestination(for: String.self) { id in
                    InstanceView(enrollment: enrollment, id: id)
                }
            }
        }

        @ViewBuilder private var placeholder: some View {
            if enrollment.instances.isEmpty {
                if enrollment.checking {
                    ProgressView("Checking Enrollment…")
                } else {
                    ContentUnavailableView(
                        "Not Enrolled",
                        systemImage: "lock.shield",
                        description: Text(
                            "Your organisation enrolls this device with authentik through device management."
                        )
                    )
                }
            }
        }
    }

    private struct EnrolledCard: View {
        let count: Int

        var body: some View {
            HStack(spacing: 14) {
                Image(systemName: "checkmark.shield")
                    .font(.title2.weight(.semibold))
                    .foregroundStyle(.tint)
                    .frame(width: 44, height: 44)
                    .background(.white, in: Circle())
                VStack(alignment: .leading, spacing: 2) {
                    Text("Single Sign-On Is On").font(.headline)
                    Text("This device signs in with ^[\(count) organisation](inflect: true).")
                        .font(.subheadline)
                }
            }
            .foregroundStyle(Color(red: 0.1, green: 0.03, blue: 0.01))
            .padding(.vertical, 6)
        }
    }

    private struct InstanceRow: View {
        let instance: Enrollment.Instance

        var body: some View {
            HStack(spacing: 12) {
                BrandIcon()
                VStack(alignment: .leading, spacing: 1) {
                    Text(instance.host)
                    if instance.error != nil {
                        Label("Couldn't reach authentik", systemImage: "wifi.exclamationmark")
                            .font(.subheadline).foregroundStyle(.orange)
                    } else {
                        Text("authentik").font(.subheadline).foregroundStyle(.secondary)
                    }
                }
            }
            .padding(.vertical, 2)
        }
    }

    /// One instance: its state and a way to open it in Safari.
    private struct InstanceView: View {
        let enrollment: Enrollment
        let id: String
        @Environment(\.dismiss) private var dismiss
        @State private var browsing = false
        @State private var confirming = false

        var body: some View {
            if let instance = enrollment.instances.first(where: { $0.id == id }) {
                content(instance)
            } else {
                ContentUnavailableView("Removed", systemImage: "lock.shield")
            }
        }

        private func content(_ instance: Enrollment.Instance) -> some View {
            List {
                Section {
                    VStack(spacing: 4) {
                        BrandIcon(size: 76)
                        Text(instance.host).font(.title.bold()).padding(.top, 10)
                        Text(instance.url.absoluteString).font(.subheadline).foregroundStyle(
                            .secondary)
                    }
                    .frame(maxWidth: .infinity)
                    .listRowBackground(Color.clear)
                }
                if let error = instance.error {
                    Section {
                        Label(error, systemImage: "wifi.exclamationmark").foregroundStyle(.orange)
                    }
                }
                Section {
                    LabeledContent("Device Name", value: UIDevice.current.name)
                    if let checkIn = instance.lastCheckIn {
                        LabeledContent(
                            "Last Check-In",
                            value: checkIn.formatted(date: .omitted, time: .shortened))
                    }
                }
                Section {
                    // Safari-backed, so the SSO extension handles it like Safari would.
                    Button("Open authentik", systemImage: "safari") { browsing = true }
                }
                #if DEBUG
                    Section {
                        Button("Remove from This Device", role: .destructive) { confirming = true }
                    } footer: {
                        Text("Managed configuration adds it back on the next launch.")
                    }
                #endif
            }
            .navigationBarTitleDisplayMode(.inline)
            .brandBarBackground()
            .refreshable { await enrollment.checkIn() }
            .fullScreenCover(isPresented: $browsing) {
                SafariView(url: instance.url).ignoresSafeArea()
            }
            .confirmationDialog(
                "Remove \(instance.host)?", isPresented: $confirming, titleVisibility: .visible
            ) {
                Button("Remove", role: .destructive) {
                    Task {
                        await enrollment.remove(instance)
                        dismiss()
                    }
                }
            }
        }
    }

    private struct SafariView: UIViewControllerRepresentable {
        let url: URL

        func makeUIViewController(context: Context) -> SFSafariViewController {
            SFSafariViewController(url: url)
        }

        func updateUIViewController(_ controller: SFSafariViewController, context: Context) {}
    }
#endif
