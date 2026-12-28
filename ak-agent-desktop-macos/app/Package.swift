// swift-tools-version: 6.2
import Foundation
import PackageDescription

// Set by the Makefile, which also generates the sources under Generated/.
let libDir = ProcessInfo.processInfo.environment["AGENT_CORE_LIB_DIR"] ?? "../../cache/_local/debug"

let package = Package(
    name: "AgentDesktop",
    platforms: [
        .macOS(.v15)
    ],
    targets: [
        .systemLibrary(name: "AgentCoreFFI", path: "Generated/AgentCoreFFI"),
        .target(
            name: "AgentCore",
            dependencies: ["AgentCoreFFI"],
            path: "Generated/AgentCore",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .unsafeFlags(["-L\(libDir)"]),
                .linkedLibrary("ak_agent_desktop_macos"),
                .linkedLibrary("iconv"),
                .linkedFramework("CoreServices"),
                .linkedFramework("CryptoKit"),
                .linkedFramework("IOKit"),
                .linkedFramework("LocalAuthentication"),
                .linkedFramework("Security"),
            ]),
        .executableTarget(
            name: "ak-agent-desktop",
            dependencies: ["AgentCore"],
            path: "Sources/AgentDesktop",
            swiftSettings: [.defaultIsolation(MainActor.self)]),
    ]
)
