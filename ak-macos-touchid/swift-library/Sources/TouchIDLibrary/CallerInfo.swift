import SwiftUI

/// `ak_platform_authz_caller::Caller`, decoded from the JSON the agent sends.
struct CallerInfo: Decodable {
    var chain: [CallerProcessInfo]
    var app: CallerAppInfo?
    var unverified: String?
    var detached: Bool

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
        guard let signer = sig.signer else {
            return SignatureBadge(label: "Ad-hoc signed", level: .neutral, detail: detail)
        }
        // Apple's own code is signed without a team.
        guard let team = sig.teamId else {
            return SignatureBadge(label: "Apple", level: .trusted, detail: detail)
        }
        return SignatureBadge(label: organization(of: signer) ?? team, level: .trusted, detail: detail)
    }

    /// `Microsoft Corporation` from `Developer ID Application: Microsoft Corporation (UBF8T346G9)`.
    private static func organization(of signer: String) -> String? {
        guard let colon = signer.range(of: ": ") else { return nil }
        var org = signer[colon.upperBound...]
        if let paren = org.range(of: " (", options: .backwards) {
            org = org[..<paren.lowerBound]
        }
        return org.isEmpty ? nil : String(org)
    }
}

struct TrustBadge: View {
    var badge: SignatureBadge

    var body: some View {
        Label(badge.label, systemImage: icon)
            .font(.system(size: 11, weight: .semibold))
            .lineLimit(1)
            .foregroundStyle(color)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(Capsule().fill(color.opacity(0.14)))
            .help(badge.detail)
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

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array(chain.reversed().enumerated()), id: \.element.id) { depth, process in
                    row(process)
                        .padding(.leading, CGFloat(min(depth, 6)) * 10)
                }
            }
            .padding(14)
        }
        // A ScrollView has no height of its own in a popover.
        .frame(width: 400, height: min(CGFloat(chain.count) * 50 + 28, 380))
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
