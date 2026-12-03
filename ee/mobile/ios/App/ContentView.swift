import SwiftUI

extension Color {
    /// authentik brand orange. Too light for text on white; text and buttons use the accent colour.
    static let brand = Color(red: 0xFD / 255, green: 0x4B / 255, blue: 0x2D / 255)
}

struct ContentView: View {
    @EnvironmentObject var model: Model

    var body: some View {
        TabView {
            Tab("Accounts", systemImage: "checkmark.shield") { AccountsView() }
            Tab("Activity", systemImage: "bell") { ActivityView() }
            Tab("Settings", systemImage: "gear") { SettingsView() }
        }
        .sheet(item: $model.sheet) { sheet in
            switch sheet {
            case .request(let p): RequestView(pending: p).presentationDetents([.large])
            case .report(let p):
                ReportView(pending: p).presentationDetents([.medium])
                    // An unanswered "no" would leave the request pending until it expires.
                    .interactiveDismissDisabled()
            case .expired: ExpiredView().presentationDetents([.medium])
            }
        }
        .alert(
            "Name This iPhone",
            isPresented: Binding(
                get: { model.naming != nil }, set: { if !$0 { model.naming = nil } }
            )
        ) {
            TextField("Device Name", text: $model.deviceName)
            Button("Cancel", role: .cancel) {}
            Button("Add Account") { model.finishEnrollment() }
        } message: {
            Text("Shown in authentik so you can tell your devices apart.")
        }
        .alert("Error", isPresented: .constant(model.error != nil)) {
            Button("OK") { model.error = nil }
        } message: {
            Text(model.error ?? "")
        }
    }
}

/// The organisation's icon from its authentik brand, or the authentik mark when it has none.
struct OrgIcon: View {
    let account: Account?
    var size: CGFloat = 40

    var body: some View {
        AsyncImage(url: account?.brandIcon.flatMap(URL.init(string:))) { phase in
            if let image = phase.image {
                image.resizable().scaledToFit().padding(size * 0.12).background(.white)
            } else {
                Image("IconWhite").resizable().scaledToFit().padding(size * 0.15).background(
                    Color.brand)
            }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: size * 0.25, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: size * 0.25, style: .continuous).strokeBorder(
                .quaternary, lineWidth: 0.5)
        )
        .accessibilityHidden(true)
    }
}

/// authentik wordmark for the navigation bar.
struct LogoToolbar: ToolbarContent {
    var body: some ToolbarContent {
        // From iOS 26 bar items sit on a glass button; the wordmark shouldn't.
        if #available(iOS 26, *) {
            ToolbarItem(placement: .topBarLeading) { logo }.sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarLeading) { logo }
        }
    }

    private var logo: some View {
        // A bare Image is sized like a bar button glyph; wrapped, it keeps the frame.
        HStack {
            Image("LogoWhite").resizable().scaledToFit()
        }
        .frame(width: 140, height: 28)
        .fixedSize()
        // The icon's mass sits high in the image; nudge it so it reads as centred with the + button.
        .offset(y: 3)
        .accessibilityElement()
        .accessibilityLabel("authentik")
    }
}

extension View {
    /// Orange navigation bar with the title scrolling in the list (see [ListTitle]).
    /// The system large title can't be used: it's drawn under the bar, so an opaque orange bar hides it.
    func brandBar(_ title: LocalizedStringKey) -> some View {
        navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            // The list shows the title; keep the bar's inline copy out of the way.
            .toolbar {
                ToolbarItem(placement: .principal) { Color.clear.frame(width: 1, height: 1) }
            }
            .brandBarBackground()
    }

    /// Just the orange behind the navigation bar, for pushed screens that keep their own title.
    func brandBarBackground() -> some View {
        toolbarColorScheme(.dark, for: .navigationBar)
            .safeAreaInset(edge: .top, spacing: 0) {
                Color.clear.frame(height: 0).background(Color.brand.ignoresSafeArea(edges: .top))
            }
    }
}

/// Large title as the list's first section, so it scrolls with the content.
struct ListTitle: View {
    let title: LocalizedStringKey

    var body: some View {
        Section {
        } header: {
            Text(title)
                .font(.largeTitle.bold())
                // Section headers force the secondary colour; an explicit label colour wins.
                .foregroundColor(Color(.label))
                .textCase(nil)
                .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 0, trailing: 0))
                .accessibilityAddTraits(.isHeader)
        }
    }
}
