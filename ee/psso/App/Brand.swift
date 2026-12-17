#if os(iOS)
    import SwiftUI

    extension Color {
        /// authentik brand orange. Too light for text on white; text and buttons use the accent
        /// colour.
        static let brand = Color(red: 0xFD / 255, green: 0x4B / 255, blue: 0x2D / 255)
    }

    /// The authentik mark on a brand-orange rounded square, as an app-style icon.
    struct BrandIcon: View {
        var size: CGFloat = 40

        var body: some View {
            Image("IconWhite").resizable().scaledToFit().padding(size * 0.15)
                .background(Color.brand)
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
            // Bar items sit on a glass button; the wordmark shouldn't.
            ToolbarItem(placement: .principal) { logo }.sharedBackgroundVisibility(.hidden)
        }

        private var logo: some View {
            // A bare Image is sized like a bar button glyph; wrapped, it keeps the frame.
            HStack {
                Image("LogoWhite").resizable().scaledToFit()
            }
            .frame(width: 140, height: 28)
            .fixedSize()
            // The icon's mass sits high in the image; nudge it so it reads as centred.
            .offset(y: 3)
            .accessibilityElement()
            .accessibilityLabel("authentik")
        }
    }

    extension View {
        /// Orange navigation bar with the system's inline title.
        func brandBar(_ title: LocalizedStringKey) -> some View {
            navigationTitle(title)
                .navigationBarTitleDisplayMode(.inline)
                .brandBarBackground()
        }

        /// Orange navigation bar with the authentik wordmark centred in place of the title; the
        /// title still names the screen for VoiceOver and the back button.
        func brandLogoBar(_ title: LocalizedStringKey) -> some View {
            brandBar(title).toolbar { LogoToolbar() }
        }

        /// Just the orange behind the navigation bar, for pushed screens that keep their own
        /// title.
        func brandBarBackground() -> some View {
            toolbarColorScheme(.dark, for: .navigationBar)
                .safeAreaInset(edge: .top, spacing: 0) {
                    Color.clear.frame(height: 0).background(
                        Color.brand.ignoresSafeArea(edges: .top))
                }
        }
    }

    /// An error shown where it happened, never as a pop-up.
    struct ErrorRow: View {
        let message: String
        let dismiss: () -> Void

        var body: some View {
            HStack(alignment: .top) {
                Label(message, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
                Spacer()
                Button("Dismiss", systemImage: "xmark", action: dismiss)
                    .labelStyle(.iconOnly).foregroundStyle(.secondary)
            }
        }
    }
#endif
