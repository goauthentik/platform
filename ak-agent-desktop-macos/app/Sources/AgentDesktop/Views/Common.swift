import AgentCore
import SwiftUI

extension Tone {
    var color: Color {
        switch self {
        case .success: .green
        case .warning: .orange
        case .danger: .red
        case .muted: .secondary
        case .primary: .accentColor
        }
    }
}

struct BadgeView: View {
    let badge: Badge

    init(_ badge: Badge) {
        self.badge = badge
    }

    var body: some View {
        Text(badge.label)
            .font(.caption.weight(.medium))
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .foregroundStyle(badge.tone.color)
            .background(badge.tone.color.opacity(0.15), in: .capsule)
            .help(badge.help)
    }
}

/// Text to paste elsewhere, with a button that copies it.
struct SnippetView: View {
    let text: String

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        HStack(alignment: .top) {
            Text(text)
                .font(.callout.monospaced())
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            CopyButton(text: text)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
        }
        .padding(8)
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 6))
    }
}

struct CopyButton: View {
    var title = "Copy"
    let text: String
    @State private var copied = false

    var body: some View {
        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
            copied = true
        } label: {
            Label(copied ? "Copied" : title, systemImage: copied ? "checkmark" : "doc.on.doc")
                .contentTransition(.symbolEffect(.replace))
        }
        .help(title)
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }
}

struct ErrorLabel: View {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var body: some View {
        Label(message, systemImage: "exclamationmark.triangle.fill")
            .foregroundStyle(.red)
            .textSelection(.enabled)
    }
}

/// A round account picture, or a placeholder without one.
struct AvatarView: View {
    let avatar: Avatar?
    let size: CGFloat
    @State private var image: NSImage?

    var body: some View {
        Group {
            if let image {
                Image(nsImage: image)
                    .resizable()
                    .scaledToFill()
            } else {
                Image(systemName: "person.crop.circle.fill")
                    .resizable()
                    .foregroundStyle(.tertiary)
            }
        }
        .frame(width: size, height: size)
        .clipShape(.circle)
        .accessibilityHidden(true)
        .task(id: avatar) {
            // Not AsyncImage, which can't show the SVGs authentik generates.
            switch avatar {
            case .data(let bytes): image = NSImage(data: bytes)
            case .url(let url):
                guard let url = URL(string: url),
                    let (data, _) = try? await URLSession.shared.data(from: url)
                else { return }
                image = NSImage(data: data)
            case nil: image = nil
            }
        }
    }
}
