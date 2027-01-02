import AgentCore
import SwiftUI

struct DiagnosticsPage: View {
    @Environment(AgentModel.self) private var model
    @State private var report: Diagnostics?
    @State private var loading = false
    @State private var error: String?
    @State private var includesSystemLogs = false
    @State private var logs: String?
    @State private var loadingLogs = false

    var body: some View {
        Form {
            if let error {
                ErrorLabel(error)
            }
            if let report {
                Section {
                    ForEach(Array(report.checks.enumerated()), id: \.offset) { _, check in
                        checkRow(check)
                    }
                } header: {
                    HStack {
                        Text("Checks")
                        BadgeView(report.summary)
                    }
                }
                ForEach(Array(report.cards.enumerated()), id: \.offset) { _, card in
                    Section(card.title) {
                        ForEach(Array(card.blocks.enumerated()), id: \.offset) { _, block in
                            BlockView(block: block)
                        }
                    }
                }
                logsSection(report)
            }
        }
        .formStyle(.grouped)
        .overlay {
            if report == nil, loading {
                ProgressView("Checking…")
            }
        }
        .navigationSubtitle("Keys and tokens are left out, so the report can be shared")
        .toolbar {
            ToolbarItemGroup {
                Button("Run Again", systemImage: "arrow.clockwise") {
                    Task { await load() }
                }
                .keyboardShortcut("r")
                .disabled(loading)
                CopyButton(title: "Copy Report", text: report?.export ?? "")
                    .disabled(report == nil)
            }
        }
        .task { await load() }
    }

    private func checkRow(_ check: Check) -> some View {
        LabeledContent {
            HStack {
                if check.reregister {
                    Button("Register Again") {
                        Task {
                            do {
                                try await model.core.reregisterApp()
                                await load()
                            } catch {
                                self.error = error.message
                            }
                        }
                    }
                }
                BadgeView(check.badge)
            }
        } label: {
            Text(check.title)
            if !check.detail.isEmpty {
                Text(check.detail).textSelection(.enabled)
            }
        }
    }

    private func logsSection(_ report: Diagnostics) -> some View {
        Section("Recent Logs") {
            Text(report.logsIntro).foregroundStyle(.secondary)
            HStack {
                if let label = report.logsSystem {
                    Toggle(label, isOn: $includesSystemLogs)
                        .toggleStyle(.checkbox)
                }
                Spacer()
                if loadingLogs {
                    ProgressView().controlSize(.small)
                }
                if let logs {
                    CopyButton(text: logs)
                }
                Button(logs == nil ? "Load Logs" : "Reload") {
                    Task { await loadLogs() }
                }
                .disabled(loadingLogs)
            }
            if let logs {
                ScrollView([.vertical, .horizontal]) {
                    Text(logs)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(height: 280)
            }
        }
    }

    private func load() async {
        loading = true
        do {
            report = try await model.core.diagnostics()
            error = nil
        } catch {
            self.error = error.message
        }
        loading = false
    }

    private func loadLogs() async {
        loadingLogs = true
        do {
            logs = try await model.core.logs(system: includesSystemLogs)
            error = nil
        } catch {
            self.error = error.message
        }
        loadingLogs = false
    }
}

private struct BlockView: View {
    let block: Block

    var body: some View {
        switch block {
        case .intro(let text):
            Text(text).foregroundStyle(.secondary)
        case .error(let text):
            ErrorLabel(text)
        case .heading(let text):
            Text(text).fontWeight(.semibold)
        case .list(let items):
            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                LabeledContent(item.label) {
                    CellView(spans: item.value)
                }
            }
        case .table(let headers, let rows):
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 16, verticalSpacing: 8) {
                if !headers.isEmpty {
                    GridRow {
                        ForEach(headers, id: \.self) { header in
                            Text(header)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            CellView(spans: cell)
                        }
                    }
                }
            }
        case .code(let summary, let text):
            DisclosureGroup(summary) {
                SnippetView(text)
            }
        }
    }
}

private struct CellView: View {
    let spans: [Span]

    var body: some View {
        HStack(spacing: 6) {
            if spans.isEmpty {
                Text("—").foregroundStyle(.secondary)
            }
            ForEach(Array(spans.enumerated()), id: \.offset) { _, span in
                switch span {
                case .text(let text): Text(text)
                case .code(let text): Text(text).font(.callout.monospaced())
                case .muted(let text): Text(text).foregroundStyle(.secondary)
                case .error(let text): Text(text).foregroundStyle(.red)
                case .badge(let badge): BadgeView(badge)
                }
            }
        }
        .textSelection(.enabled)
    }
}
