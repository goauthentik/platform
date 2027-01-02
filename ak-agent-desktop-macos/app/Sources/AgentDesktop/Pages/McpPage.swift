import AgentCore
import SwiftUI

struct McpPage: View {
    private let clients = mcpClients()
    @State private var selected = 0

    var body: some View {
        let client = clients[selected]
        Form {
            Section {
                Text(
                    """
                    The authentik CLI includes an MCP server (`ak mcp`) that lets AI agents access \
                    your applications on your behalf. Make sure `ak` is on your PATH, then add it \
                    to your client.
                    """)
                Text(
                    """
                    To use a specific profile, add `-p <profile>` to the command, e.g. \
                    `ak mcp -p work`. Without it, the active profile is used.
                    """
                )
                .foregroundStyle(.secondary)
            }
            Section {
                Picker("Client", selection: $selected) {
                    ForEach(clients.indices, id: \.self) { index in
                        Text(clients[index].name)
                    }
                }
                if let url = client.installUrl.flatMap(URL.init(string:)) {
                    LabeledContent("Set up automatically") {
                        Link("Install in \(client.name)", destination: url)
                            .buttonStyle(.borderedProminent)
                    }
                }
                ForEach(Array(client.steps.enumerated()), id: \.offset) { index, step in
                    StepView(number: index + 1, step: step)
                }
            } footer: {
                if let url = URL(string: client.docsUrl) {
                    Link("\(client.name) MCP documentation", destination: url)
                }
            }
        }
        .formStyle(.grouped)
        .navigationSubtitle("Let AI agents use your applications")
    }
}

private struct StepView: View {
    let number: Int
    let step: [Inline]

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Image(systemName: "\(number).circle.fill")
                .foregroundStyle(.secondary)
            VStack(alignment: .leading) {
                Text(text)
                ForEach(snippets, id: \.self) { snippet in
                    SnippetView(snippet)
                }
            }
        }
    }

    private var text: AttributedString {
        step.reduce(into: AttributedString()) { result, inline in
            var part: AttributedString
            switch inline {
            case .text(let text):
                part = AttributedString(text)
            case .code(let text):
                part = AttributedString(text)
                part.inlinePresentationIntent = .code
            case .strong(let text):
                part = AttributedString(text)
                part.inlinePresentationIntent = .stronglyEmphasized
            case .snippet:
                return
            }
            result += part
        }
    }

    private var snippets: [String] {
        step.compactMap { inline in
            if case .snippet(let text) = inline { text } else { nil }
        }
    }
}
