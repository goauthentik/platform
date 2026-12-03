import AVFoundation
import SwiftUI
import VisionKit

struct AccountsView: View {
    @EnvironmentObject var model: Model
    @State private var scanning = false
    @State private var scanned: String?
    @State private var cameraDenied = false

    var body: some View {
        NavigationStack {
            List {
                ListTitle(title: "Accounts")
                if let error = model.error {
                    Section {
                        HStack(alignment: .top) {
                            Label(error, systemImage: "exclamationmark.triangle.fill")
                                .foregroundStyle(.red)
                            Spacer()
                            Button("Dismiss", systemImage: "xmark") { model.error = nil }
                                .labelStyle(.iconOnly).foregroundStyle(.secondary)
                        }
                    }
                }
                if !model.accounts.isEmpty {
                    Section { ProtectedCard(count: model.accounts.count) }
                        .listRowBackground(
                            Color.brand.overlay(alignment: .topTrailing) {
                                Image("IconWhite").resizable().frame(width: 150, height: 150)
                                    .opacity(0.22).offset(x: 34, y: -26)
                            }
                            .clipped()
                        )
                    Section {
                        ForEach(model.accounts) { account in
                            NavigationLink(value: account) { AccountRow(account: account) }
                        }
                    }
                    if !model.activity.isEmpty {
                        Section("Recent") {
                            ForEach(model.activity.prefix(3)) { ActivityRow(item: $0) }
                        }
                    }
                }
            }
            .overlay {
                if model.accounts.isEmpty {
                    ContentUnavailableView(
                        "No Accounts",
                        systemImage: "qrcode.viewfinder",
                        description: Text("Tap + to scan the enrollment QR code from authentik.")
                    )
                }
            }
            .brandBar("Accounts")
            .refreshable { await model.refresh() }
            .alert("Camera Access Needed", isPresented: $cameraDenied) {
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) {
                        UIApplication.shared.open(url)
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Allow camera access in Settings to scan the enrollment QR code.")
            }
            .navigationDestination(for: Account.self) { AccountView(account: $0) }
            .toolbar {
                LogoToolbar()
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button("Scan QR Code", systemImage: "qrcode.viewfinder") {
                            Task { await scan() }
                        }
                        .disabled(!DataScannerViewController.isSupported)
                        // The simulator has no camera; copy the QR link and paste it instead.
                        PasteButton(payloadType: String.self) { links in
                            if let link = links.first { model.addAccount(uri: link) }
                        }
                    } label: {
                        Label("Add Account", systemImage: "plus")
                    }
                    .tint(.white)
                }
            }
            // Enroll after the scanner is gone, so the naming prompt has somewhere to appear.
            .sheet(
                isPresented: $scanning,
                onDismiss: {
                    if let link = scanned { model.addAccount(uri: link) }
                    scanned = nil
                }
            ) {
                Scanner { link in
                    scanned = link
                    scanning = false
                }
                .ignoresSafeArea()
            }
        }
    }

    /// Opens the scanner, asking for camera access first; the scanner itself only shows black without it.
    private func scan() async {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: scanning = true
        case .notDetermined:
            if await AVCaptureDevice.requestAccess(for: .video) {
                scanning = true
            } else {
                cameraDenied = true
            }
        default: cameraDenied = true
        }
    }
}

private struct ProtectedCard: View {
    let count: Int

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: "checkmark.shield")
                .font(.title2.weight(.semibold))
                .foregroundStyle(.tint)
                .frame(width: 44, height: 44)
                .background(.white, in: Circle())
            VStack(alignment: .leading, spacing: 2) {
                Text("You're Protected").font(.headline)
                Text("Sign-in requests are on for ^[\(count) account](inflect: true).").font(
                    .subheadline)
            }
        }
        .foregroundStyle(Color(red: 0.1, green: 0.03, blue: 0.01))
        .padding(.vertical, 6)
    }
}

private struct AccountRow: View {
    @EnvironmentObject var model: Model
    let account: Account

    var body: some View {
        HStack(spacing: 12) {
            OrgIcon(account: account)
            VStack(alignment: .leading, spacing: 1) {
                Text(account.name)
                if account.removed == true {
                    Label("Removed in authentik", systemImage: "exclamationmark.triangle.fill")
                        .font(.subheadline).foregroundStyle(.red)
                } else if model.accountErrors[account.id] != nil {
                    Label("Couldn't reach the server", systemImage: "wifi.exclamationmark")
                        .font(.subheadline).foregroundStyle(.orange)
                } else {
                    Text(
                        [account.username, account.host].compactMap { $0 }.joined(separator: " · ")
                    )
                    .font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, 2)
    }
}

struct AccountView: View {
    @EnvironmentObject var model: Model
    @Environment(\.dismiss) private var dismiss
    let account: Account
    @State private var confirming = false

    var body: some View {
        List {
            Section {
                VStack(spacing: 4) {
                    OrgIcon(account: account, size: 76)
                    Text(account.name).font(.title.bold()).padding(.top, 10)
                    Text(account.host).font(.subheadline).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .listRowBackground(Color.clear)
            }
            if account.removed == true {
                Section {
                    Label(
                        "This iPhone was removed from \(account.name) in authentik. Remove the account here and add it again to keep getting sign-in requests.",
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .foregroundStyle(.red)
                }
            } else if let error = model.accountErrors[account.id] {
                Section {
                    Label(error, systemImage: "wifi.exclamationmark").foregroundStyle(.orange)
                }
            }
            Section {
                if let user = account.username { LabeledContent("User", value: user) }
                LabeledContent("Device Name", value: account.deviceName ?? UIDevice.current.model)
                if let added = account.added {
                    LabeledContent(
                        "Added", value: added.formatted(date: .abbreviated, time: .omitted))
                }
            }
            Section {
                Button("Remove from This iPhone", role: .destructive) { confirming = true }
            } footer: {
                Text(
                    "The keys for this account never leave this iPhone and can't be backed up. On a new phone, add the account again."
                )
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .brandBarBackground()
        .confirmationDialog(
            "Remove \(account.name)?", isPresented: $confirming, titleVisibility: .visible
        ) {
            Button("Remove", role: .destructive) {
                model.remove(account)
                dismiss()
            }
        } message: {
            Text("You won't get sign-in requests from \(account.name) on this iPhone anymore.")
        }
    }
}
