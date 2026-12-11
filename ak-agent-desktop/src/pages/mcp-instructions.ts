import "../elements/code-copy.js";
import { chevron, pageHeader, pageStyles } from "../elements/page.js";

import { openUrl } from "@tauri-apps/plugin-opener";

import { css, html, LitElement, TemplateResult } from "lit";
import { customElement, state } from "lit/decorators.js";

const NAME = "authentik";
const SERVER = { command: "ak", args: ["mcp"] };

const json = (v: unknown) => JSON.stringify(v, null, 2);

interface Client {
    name: string;
    install?: string;
    docs?: string;
    steps: (snippet: (s: string) => TemplateResult) => TemplateResult[];
}

const CLIENTS: Client[] = [
    {
        name: "Claude Code",
        docs: "https://docs.claude.com/en/docs/claude-code/mcp",
        steps: (s) => [
            html`Run in your terminal: ${s(`claude mcp add ${NAME} -- ak mcp`)}`,
            html`Check the connection with <code>/mcp</code> inside Claude Code.`,
        ],
    },
    {
        name: "Claude Desktop",
        docs: "https://modelcontextprotocol.io/quickstart/user",
        steps: (s) => [
            html`Open <strong>Settings → Developer → Edit Config</strong> to open
                <code>claude_desktop_config.json</code>.`,
            html`Add the server: ${s(json({ mcpServers: { [NAME]: SERVER } }))}`,
            html`Restart Claude Desktop.`,
        ],
    },
    {
        name: "Codex CLI",
        docs: "https://developers.openai.com/codex/mcp",
        steps: (s) => [
            html`Run in your terminal: ${s(`codex mcp add ${NAME} -- ak mcp`)}`,
            html`Or edit <code>~/.codex/config.toml</code>:
                ${s(`[mcp_servers.${NAME}]\ncommand = "ak"\nargs = ["mcp"]`)}`,
        ],
    },
    {
        name: "Cursor",
        install: `cursor://anysphere.cursor-deeplink/mcp/install?name=${NAME}&config=${btoa(JSON.stringify(SERVER))}`,
        docs: "https://docs.cursor.com/context/mcp",
        steps: (s) => [
            html`Or manually: open <strong>Cursor Settings → MCP</strong> and select
                <strong>New MCP Server</strong>.`,
            html`Add the server: ${s(json({ mcpServers: { [NAME]: SERVER } }))}`,
        ],
    },
    {
        name: "VS Code",
        install: `vscode:mcp/install?${encodeURIComponent(JSON.stringify({ name: NAME, ...SERVER }))}`,
        docs: "https://code.visualstudio.com/docs/copilot/chat/mcp-servers",
        steps: (s) => [
            html`Or manually: open the command palette and run <strong>MCP: Add Server</strong>.`,
            html`Select <strong>Command (stdio)</strong> and enter ${s("ak mcp")}`,
            html`Enter the name <strong>${NAME}</strong>.`,
            html`Or add it to <code>.vscode/mcp.json</code>:
                ${s(json({ servers: { [NAME]: { type: "stdio", ...SERVER } } }))}`,
        ],
    },
    {
        name: "Gemini CLI",
        docs: "https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md",
        steps: (s) => [
            html`Edit <code>~/.gemini/settings.json</code>:
                ${s(json({ mcpServers: { [NAME]: SERVER } }))}`,
            html`Restart Gemini CLI.`,
        ],
    },
    {
        name: "Zed",
        docs: "https://zed.dev/docs/ai/mcp",
        steps: (s) => [
            html`Open Zed settings (<strong>⌘ + ,</strong>).`,
            html`Add the server: ${s(json({ context_servers: { [NAME]: SERVER } }))}`,
        ],
    },
    {
        name: "OpenCode",
        docs: "https://opencode.ai/docs/mcp-servers",
        steps: (s) => [
            html`Edit <code>~/.config/opencode/opencode.json</code>:
                ${s(
                    json({
                        $schema: "https://opencode.ai/config.json",
                        mcp: { [NAME]: { type: "local", command: ["ak", "mcp"] } },
                    }),
                )}`,
            html`Restart OpenCode.`,
        ],
    },
];

@customElement("ak-mcp-instructions")
export class McpInstructions extends LitElement {
    static styles = [
        pageStyles,
        css`
            summary {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
                cursor: pointer;
                list-style: none;
            }
            summary::-webkit-details-marker {
                display: none;
            }
            summary .section-title {
                margin: 0;
            }
            details[open] summary {
                margin-bottom: var(--ak-global--spacer--sm);
            }
            .docs {
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--ink--muted);
                margin: 0;
            }
            .filters {
                margin-bottom: var(--ak-global--spacer--sm);
            }
            ol {
                margin: 0 0 12px;
                padding-left: 20px;
            }
            li {
                margin-bottom: 8px;
            }
            .install {
                margin-bottom: 12px;
            }
            .install button {
                padding: 6px 16px;
                border: none;
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--primary);
                color: var(--ak-global--color--surface);
                font: inherit;
                cursor: pointer;
            }
            .install button:hover {
                background: var(--ak-global--color--primary--active);
            }
            a {
                color: var(--ak-global--color--link);
                cursor: pointer;
                text-decoration: var(--ak-global--link--text-decoration);
            }
            a:hover {
                text-decoration: var(--ak-global--link--text-decoration--hover);
            }
        `,
    ];

    @state()
    private selected = CLIENTS[0];

    private _snippet = (text: string) => html`<ak-code-copy .text=${text}></ak-code-copy>`;

    render() {
        const c = this.selected;

        return html`
            ${pageHeader(
                "MCP",
                html`The authentik CLI includes an MCP server (<code>ak mcp</code>) that lets AI
                    agents access your applications on your behalf.`,
            )}
            <details class="section" open>
                <summary>
                    ${chevron}
                    <h2 class="section-title">Connect a client</h2>
                </summary>
                <p class="intro">
                    Make sure <code>ak</code> is on your <code>PATH</code>, then add it to your
                    client:
                </p>
                <p class="intro">
                    To use a specific profile, add <code>-p &lt;profile&gt;</code> to the command
                    (e.g. <code>ak mcp -p work</code>). Without <code>-p</code>, the currently
                    active profile is used.
                </p>
                <div class="filters" role="tablist">
                    ${CLIENTS.map(
                        (client) => html`
                            <button
                                role="tab"
                                aria-selected=${client === c}
                                @click=${() => (this.selected = client)}
                            >
                                ${client.name}
                            </button>
                        `,
                    )}
                </div>
                ${
                    c.install
                        ? html`<div class="install">
                              <button @click=${() => openUrl(c.install!)}>
                                  Install in ${c.name}
                              </button>
                          </div>`
                        : null
                }
                <ol>
                    ${c.steps(this._snippet).map((step) => html`<li>${step}</li>`)}
                </ol>
                ${
                    c.docs
                        ? html`<p class="docs">
                              For more details, see the
                              <a @click=${() => openUrl(c.docs!)}>${c.name} MCP documentation</a>.
                          </p>`
                        : null
                }
            </details>
        `;
    }
}
