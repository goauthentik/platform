import SwiftUI

/// `ak_platform_authz_caller::Caller`, decoded from the JSON the agent sends.
struct CallerInfo: Decodable {
    var chain: [CallerProcessInfo]
    var app: CallerAppInfo?
    var unverified: String?
    var detached: Bool
    var aiAgent: AiAgentInfo?

    /// The app's own process, whose signature the header shows.
    var appProcess: CallerProcessInfo? {
        guard let app else { return nil }
        return chain.first { $0.pid == app.pid }
    }

    var warnings: [String] {
        var warnings: [String] = []
        if let unverified {
            warnings.append("Couldn't verify the caller: \(unverified).")
        }
        if detached {
            warnings.append(
                "Started by a process that has since exited, so the app it came from is unknown."
            )
        }
        return warnings
    }
}

/// The AI coding agent a request runs under.
struct AiAgentInfo: Decodable {
    var name: String
    /// The agent's conversation, if it names it.
    var session: String?
    /// Whether its process carries its vendor's signature; nil when there's nothing to check.
    var vendorSigned: Bool?
}

struct CallerAppInfo: Decodable {
    var pid: UInt32
    var name: String
    var path: String
    var bundleId: String?
}

struct CallerProcessInfo: Decodable, Identifiable {
    var pid: UInt32
    var name: String
    var exe: String?
    var cmdline: String
    var signature: SignatureInfo?
    var user: String?

    var id: UInt32 { pid }
}

struct SignatureInfo: Decodable {
    var valid: Bool
    var identifier: String?
    var teamId: String?
    var signer: String?
}

/// How far a code signature can be trusted, at a glance.
struct SignatureBadge {
    enum Level {
        case trusted, neutral, warning
    }

    var label: String
    var level: Level
    /// Signer, team and identifier, for the tooltip.
    var detail: String

    static func of(_ sig: SignatureInfo?) -> SignatureBadge {
        guard let sig else {
            return SignatureBadge(label: "Unsigned", level: .warning, detail: "No code signature")
        }
        let detail = [sig.signer, sig.teamId.map { "Team \($0)" }, sig.identifier]
            .compactMap { $0 }
            .joined(separator: "\n")
        if !sig.valid {
            return SignatureBadge(label: "Invalid signature", level: .warning, detail: detail)
        }
        // Ad-hoc signatures carry no certificate.
        guard sig.signer != nil else {
            return SignatureBadge(label: "Ad-hoc signed", level: .neutral, detail: detail)
        }
        // Who signed it is in the tooltip; at a glance only signed or not matters.
        return SignatureBadge(label: "Signed", level: .trusted, detail: detail)
    }
}

/// A colored seal and a word, with the signer in the tooltip. The color is only on the
/// icon: tinted text on a tinted background is hard to read, above all in a popover.
struct TrustBadge: View {
    var badge: SignatureBadge

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: icon)
                .foregroundStyle(color)
            Text(badge.label)
                .foregroundStyle(badge.level == .warning ? .primary : .secondary)
        }
        .font(.system(size: 11.5, weight: .medium))
        .lineLimit(1)
        .help(badge.detail)
        .accessibilityElement(children: .combine)
    }

    private var icon: String {
        switch badge.level {
        case .trusted: "checkmark.seal.fill"
        case .neutral: "seal"
        case .warning: "exclamationmark.triangle.fill"
        }
    }

    private var color: Color {
        switch badge.level {
        case .trusted: .green
        case .neutral: .secondary
        case .warning: .orange
        }
    }
}

/// Every process from the app down to the one that connected.
struct ProcessChainView: View {
    var chain: [CallerProcessInfo]

    /// Height of the rows, measured; rows differ with how far their command wraps.
    @State private var contentHeight: CGFloat = 0

    /// Taller chains scroll.
    private static let maxHeight: CGFloat = 380

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array(chain.reversed().enumerated()), id: \.element.id) { depth, process in
                    row(process)
                        .padding(.leading, CGFloat(min(depth, 6)) * 10)
                }
            }
            .padding(14)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { contentHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        // A ScrollView has no height of its own in a popover, so it gets the rows'.
        .frame(width: 400, height: min(contentHeight, Self.maxHeight))
        // It takes focus when the popover opens; the ring around it is just noise.
        .focusEffectDisabled()
    }

    private func row(_ process: CallerProcessInfo) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(process.name)
                    .font(.system(size: 12, weight: .semibold))
                    .lineLimit(1)
                Text("PID \(process.pid)" + (process.user.map { " · \($0)" } ?? ""))
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 8)
                TrustBadge(badge: .of(process.signature))
            }
            let command = process.cmdline.isEmpty ? (process.exe ?? "") : process.cmdline
            Text(command)
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .help(command)
        }
    }
}
