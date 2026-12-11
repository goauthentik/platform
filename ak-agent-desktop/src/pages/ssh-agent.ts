import "../elements/ssh-status-badge.js";
import {
    getSettings,
    getSshConfig,
    Settings,
    SshConfig,
    SshStatus,
    SshStatusResponse,
} from "../bridge.js";
import "../elements/code-copy.js";

import { pageHeader, pageStyles } from "../elements/page.js";

import { platform } from "@tauri-apps/plugin-os";

import { css, html, LitElement, nothing } from "lit";
import { customElement, property, state } from "lit/decorators.js";

@customElement("ak-ssh-agent")
export class SshAgent extends LitElement {
    static styles = [
        pageStyles,
        css`
            .hosts {
                margin: 0;
                padding: 0;
                list-style: none;
            }
            .hosts li {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
                padding: var(--ak-global--spacer--xs) 0;
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            label {
                display: block;
                margin-bottom: var(--ak-global--spacer--xs);
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
            }
        `,
    ];

    @property({ attribute: false })
    sshStatus?: SshStatusResponse;

    @state()
    private config?: SshConfig;

    @state()
    private settings?: Settings;

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        this.config = await getSshConfig();
        this.settings = (await getSettings()).effective;
    }

    private _snippet(text: string) {
        return html`<ak-code-copy .text=${text}></ak-code-copy>`;
    }

    private _statusHint() {
        const hints: Record<SshStatus, string | undefined> = {
            active: undefined,
            partial:
                "Your SSH config uses this agent for some hosts only. Other hosts use the agent below.",
            unconfigured:
                "Your SSH config doesn't use this agent yet. Other hosts use the agent below.",
            notRunning: "The SSH agent socket doesn't exist. Try restarting authentik Agent.",
        };

        const hint = this.sshStatus && hints[this.sshStatus.status];

        if (!hint) return html`<p class="intro">SSH uses this agent for every host.</p>`;

        return html`<p class="intro">
            ${hint}
            ${
                this.sshStatus?.identityAgent && this.sshStatus.status !== "notRunning"
                    ? html`<br /><code>${this.sshStatus.identityAgent}</code>`
                    : nothing
            }
        </p>`;
    }

    private _fallback(c: SshConfig) {
        const fallback = this.settings?.ssh_fallback_agent;

        const builtin =
            this.settings?.ssh?.builtin_passthrough_hosts === false
                ? []
                : (c.builtinPassthroughHosts ?? []);

        // known_hosts lines start with the host name.
        const extra = new Set(
            fallback?.extra_passthrough_hosts?.map((l) => l.trim().split(/\s+/)[0]),
        );

        const hosts = [
            ...builtin.map((h) => [h, "Built-in"]),
            ...[...extra].map((h) => [h, "Added in Settings"]),
        ];

        return html`<section class="section">
            <h2 class="section-title">Fallback agent</h2>
            <p class="intro">
                ${
                    fallback?.socket_path
                        ? html`Hosts not managed by authentik are forwarded to
                              <code>${fallback.socket_path}</code>.`
                        : "Hosts not managed by authentik aren't forwarded to another agent."
                }
                Change this in Settings.
            </p>
            ${
                hosts.length
                    ? html`<p class="intro">
                              These hosts always skip
                              authentik${fallback?.socket_path ? nothing : ", once a fallback agent is set"}:
                          </p>
                          <ul class="hosts">
                              ${hosts.map(
                                  ([host, source]) =>
                                      html`<li>
                                          <code>${host}</code>
                                          <span class="badge muted">${source}</span>
                                      </li>`,
                              )}
                          </ul>`
                    : nothing
            }
        </section>`;
    }

    render() {
        if (!this.config) return nothing;
        const c = this.config;

        return html`
            ${pageHeader(
                "SSH Agent",
                "Signs SSH connections to authentik-managed hosts with your active profile. Each use goes through Authorizations.",
                html`<ak-ssh-status-badge .status=${this.sshStatus?.status}></ak-ssh-status-badge>`,
            )}
            <div class="grid">
                <section class="section">
                    <h2 class="section-title">Setup status</h2>
                    ${this._statusHint()}
                </section>
                <section class="section">
                    <h2 class="section-title">Use it in SSH</h2>
                    <p class="intro">Add this to <code>~/.ssh/config</code>:</p>
                    ${this._snippet(`Host *\n    IdentityAgent "${c.socketPath}"`)}
                    <p class="intro">Or set it for your current shell:</p>
                    ${this._snippet(
                        platform() === "windows"
                            ? `$env:SSH_AUTH_SOCK = "${c.socketPath}"`
                            : `export SSH_AUTH_SOCK="${c.socketPath}"`,
                    )}
                </section>
            </div>
            ${
                Object.keys(c.profileSocketPaths).length
                    ? html`<section class="section">
                          <h2 class="section-title">Profile agents</h2>
                          <p class="intro">
                              To always use a specific profile regardless of the active one, use
                              that profile's socket instead:
                          </p>
                          ${Object.entries(c.profileSocketPaths).map(
                              ([name, path]) =>
                                  html`<label>${name}</label>${this._snippet(
                                          `IdentityAgent "${path}"`,
                                      )}`,
                          )}
                      </section>`
                    : nothing
            }
            ${this._fallback(c)}
        `;
    }
}
