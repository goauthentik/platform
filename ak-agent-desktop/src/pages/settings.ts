import {
    getSettings,
    getSshConfig,
    RememberOperation,
    setSettings,
    Settings as AgentSettings,
    SettingsResponse,
    SshConfig,
    testPrompt,
} from "../bridge.js";
import { pageHeader, pageStyles } from "../elements/page.js";

import { platform } from "@tauri-apps/plugin-os";

import { css, html, LitElement, nothing, TemplateResult } from "lit";
import { customElement, state } from "lit/decorators.js";

const SECTIONS = [
    ["remember", "Remember decisions"],
    ["ssh", "SSH agent"],
    ["general", "General"],
    ["experimental", "Experimental"],
] as const;

/** Defaults from `AuthorizationSettings::remember` in ak-agent, in seconds. */
const REMEMBER: [RememberOperation, string, number, number][] = [
    ["whoami", "Reading account info", 0, 0],
    ["current_token", "Handing out the session token", 300, 900],
    ["token_exchange", "Getting a token for an application", 1800, 1],
    ["ssh_login", "Logging in to an SSH host", 1800, 300],
    ["authorize", "Other approvals", 7200, 300],
];

type Tree = Record<string, unknown>;

function getPath(obj: unknown, path: string[]): unknown {
    return path.reduce<unknown>((v, k) => (v as Tree | undefined)?.[k], obj);
}

/** Sets `path` in `obj`, creating parents. `undefined` removes the value, so the default applies. */
function setPath(obj: Tree, path: string[], value: unknown) {
    const parent = path.slice(0, -1).reduce<Tree>((o, k) => (o[k] ??= {}) as Tree, obj);
    const key = path[path.length - 1];

    if (value === undefined) delete parent[key];
    else parent[key] = value;
}

@customElement("ak-settings")
export class Settings extends LitElement {
    static styles = [
        pageStyles,
        css`
            .section {
                padding: 0;
            }
            .section-title {
                margin: 0;
                padding: var(--ak-global--spacer--md) var(--ak-global--spacer--lg)
                    var(--ak-global--spacer--sm);
            }
            .row {
                display: flex;
                align-items: center;
                justify-content: space-between;
                gap: var(--ak-global--spacer--md);
                padding: var(--ak-global--spacer--sm) var(--ak-global--spacer--lg);
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            .row.stacked {
                display: block;
            }
            .section > .intro {
                padding: 0 var(--ak-global--spacer--lg);
            }
            .layout {
                display: flex;
                align-items: flex-start;
                gap: var(--ak-global--spacer--xl);
            }
            .column {
                flex: 1;
                min-width: 0;
                display: grid;
                gap: var(--ak-global--spacer--lg);
            }
            .section {
                scroll-margin-top: var(--ak-global--spacer--lg);
            }
            .toc {
                position: sticky;
                top: var(--ak-global--spacer--lg);
                flex: 0 0 12rem;
                display: flex;
                flex-direction: column;
                border-left: var(--ak-global--border-width--sm) solid
                    var(--ak-global--color--border);
            }
            .toc a {
                padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
                margin-left: calc(-1 * var(--ak-global--border-width--sm));
                border-left: var(--ak-global--border-width--md) solid transparent;
                color: var(--ak-global--color--ink--muted);
                text-decoration: none;
                cursor: pointer;
            }
            .toc a:hover {
                color: var(--ak-global--color--ink);
            }
            .toc a[aria-current="true"] {
                border-left-color: var(--ak-global--color--active);
                color: var(--ak-global--color--active);
                font-weight: var(--ak-global--font-weight--semi-bold);
            }
            .hint {
                display: block;
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--ink--muted);
            }
            .locked {
                display: block;
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--warning--deep);
            }
            input[role="switch"] {
                appearance: none;
                flex-shrink: 0;
                width: 40px;
                height: 24px;
                margin: 0;
                padding: 2px;
                border-radius: var(--ak-global--radius--pill);
                background: var(--ak-global--color--border);
                cursor: pointer;
                transition: background 0.15s;
            }
            input[role="switch"]::before {
                content: "";
                display: block;
                width: 20px;
                height: 20px;
                border-radius: 50%;
                background: white;
                transition: transform 0.15s;
            }
            input[role="switch"]:checked {
                background: var(--ak-global--color--active);
            }
            input[role="switch"]:checked::before {
                transform: translateX(16px);
            }
            input[role="switch"]:disabled {
                opacity: 0.5;
                cursor: default;
            }
            input:not([role="switch"]),
            textarea {
                font-family: var(--ak-global--font-family--code);
                font-size: var(--ak-global--font-size--xs);
                padding: var(--ak-global--spacer--form-element) var(--ak-global--spacer--sm);
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--surface--muted);
                color: var(--ak-global--color--ink);
            }
            .row.stacked input,
            textarea {
                display: block;
                box-sizing: border-box;
                width: 100%;
                margin-top: var(--ak-global--spacer--xs);
                resize: vertical;
            }
            table {
                width: 100%;
                border-collapse: collapse;
            }
            th,
            td {
                padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--lg);
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                text-align: left;
            }
            th {
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
                color: var(--ak-global--color--ink--muted);
            }
            td input {
                width: 6rem;
            }
            .actions {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            .error {
                color: var(--ak-global--color--danger);
            }
        `,
    ];

    @state()
    private settings?: SettingsResponse;

    /** Section currently scrolled to, highlighted in the table of contents. */
    @state()
    private current: (typeof SECTIONS)[number][0] = "remember";

    private _observer?: IntersectionObserver;

    @state()
    private ssh?: SshConfig;

    @state()
    private error?: string;

    /** Result of the last test prompt. */
    @state()
    private testResult?: string;

    @state()
    private testing = false;

    disconnectedCallback(): void {
        super.disconnectedCallback();
        this._observer?.disconnect();
        this._observer = undefined;
    }

    // Sections only exist once settings loaded, so start observing them after that render.
    updated() {
        const sections = this.renderRoot.querySelectorAll("section[id]");

        if (this._observer || !sections.length) return;

        const visible = new Set<string>();

        // The section in the top part of the window is the current one.
        this._observer = new IntersectionObserver(
            (entries) => {
                for (const e of entries) {
                    if (e.isIntersecting) visible.add(e.target.id);
                    else visible.delete(e.target.id);
                }

                const first = SECTIONS.find(([id]) => visible.has(id));

                if (first) this.current = first[0];
            },
            { rootMargin: "0px 0px -60% 0px" },
        );

        sections.forEach((s) => this._observer?.observe(s));
    }

    private _jump(id: (typeof SECTIONS)[number][0]) {
        this.renderRoot.querySelector(`#${id}`)?.scrollIntoView({ behavior: "smooth" });
        this.current = id;
    }

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        this.settings = await getSettings();
        this.ssh = await getSshConfig();
    }

    private async _save(path: string[], value: unknown) {
        if (!this.settings) return;
        const user = structuredClone(this.settings.user);

        setPath(user as Tree, path, value);

        try {
            await setSettings(user);
            this.error = undefined;
        } catch (exc) {
            this.error = String(exc);
        }

        this.settings = await getSettings();

        this.dispatchEvent(
            new CustomEvent("ak-settings-changed", { bubbles: true, composed: true }),
        );
    }

    private _locked(path: string[]) {
        return getPath(this.settings?.policy, path) !== undefined;
    }

    private _row(label: string, hint: unknown, control: TemplateResult, locked = false) {
        return html`<label class="row">
            <span>
                ${label} ${hint ? html`<span class="hint">${hint}</span>` : nothing}
                ${locked ? html`<span class="locked">Managed by your administrator.</span>` : nothing}
            </span>
            ${control}
        </label>`;
    }

    /** A switch for a boolean setting, which is only written when it differs from `def`. */
    private _switch(path: string[], label: string, hint: unknown, def: boolean) {
        const locked = this._locked(path);
        const checked = (getPath(this.settings?.effective, path) as boolean | undefined) ?? def;

        return this._row(
            label,
            hint,
            html`<input
                type="checkbox"
                role="switch"
                .checked=${checked}
                ?disabled=${locked}
                @change=${(ev: Event) => {
                    const on = (ev.target as HTMLInputElement).checked;
                    this._save(path, on === def ? undefined : on);
                }}
            />`,
            locked,
        );
    }

    private async _test() {
        this.testing = true;
        this.testResult = undefined;

        try {
            this.testResult = (await testPrompt()) ? "Approved" : "Denied";
        } catch (exc) {
            this.testResult = `Failed: ${exc}`;
        } finally {
            this.testing = false;
        }
    }

    private _experimentalSection() {
        return html`<section class="section" id="experimental">
            <h2 class="section-title">Experimental</h2>
            <p class="intro">These features may change or go away in any release.</p>
            ${
                platform() === "macos" || platform() === "linux"
                    ? html`${this._switch(
                              ["experimental", "custom_prompt"],
                              "authentik prompt (preview)",
                              platform() === "macos"
                                  ? "Shows the requesting app, its code signature, the command you " +
                                        "ran and the processes in between, with Touch ID built in. " +
                                        "Off uses the standard macOS dialog."
                                  : "Shows the requesting app, the command you ran and the processes " +
                                        "in between. Off uses your desktop's standard dialog.",
                              false,
                          )}
                          <div class="row">
                              <span class="actions">
                                  <button @click=${this._test} ?disabled=${this.testing}>
                                      Show test prompt
                                  </button>
                                  ${this.testResult ?? nothing}
                              </span>
                          </div>`
                    : html`<div class="row"><span class="hint">None on this platform.</span></div>`
            }
        </section>`;
    }

    private _duration(op: RememberOperation, kind: "allow" | "deny", def: number) {
        const path = ["authorization", "remember", op, kind];
        const value = getPath(this.settings?.user, path) as number | undefined;
        const max = getPath(this.settings?.policy, path) as number | undefined;

        return html`<td>
            <input
                type="number"
                min="0"
                aria-label="${op} ${kind}"
                .value=${value?.toString() ?? ""}
                placeholder=${def}
                @change=${(ev: Event) => {
                    const v = (ev.target as HTMLInputElement).valueAsNumber;
                    this._save(path, Number.isNaN(v) ? undefined : v);
                }}
            />
            ${max !== undefined ? html`<span class="locked">At most ${max}s.</span>` : nothing}
        </td>`;
    }

    private _rememberSection() {
        return html`<section class="section" id="remember">
            <h2 class="section-title">Remember decisions</h2>
            <p class="intro">
                Seconds an answer to a prompt is reused for the same app. Leave empty for the
                default.
            </p>
            <table>
                <tr>
                    <th>Request</th>
                    <th>Allowed</th>
                    <th>Denied</th>
                </tr>
                ${REMEMBER.map(
                    ([op, label, allow, deny]) =>
                        html`<tr>
                            <td>${label}</td>
                            ${this._duration(op, "allow", allow)}
                            ${this._duration(op, "deny", deny)}
                        </tr>`,
                )}
            </table>
        </section>`;
    }

    private _setFallback(change: Partial<NonNullable<AgentSettings["ssh_fallback_agent"]>>) {
        const current = this.settings?.user.ssh_fallback_agent;
        const next = { socket_path: "", ...current, ...change };

        this._save(["ssh_fallback_agent"], next.socket_path ? next : undefined);
    }

    private _sshSection() {
        const locked = this._locked(["ssh_fallback_agent"]);
        const fallback = this.settings?.effective.ssh_fallback_agent;

        return html`<section class="section" id="ssh">
            <h2 class="section-title">SSH agent</h2>
            ${this._switch(
                ["ssh", "enabled"],
                "Serve the SSH agent",
                "Takes effect after authentik Agent restarts.",
                true,
            )}
            ${this._switch(
                ["ssh", "agent_tunnel"],
                "Agent tunnel",
                "Lets remote hosts you SSH into with agent forwarding call this agent. Prompts still apply.",
                true,
            )}
            <label class="row stacked">
                Fallback agent socket
                <span class="hint"
                    >Hosts not managed by authentik, such as github.com, are forwarded to this
                    agent. Leave empty to not forward them.</span
                >
                ${locked ? html`<span class="locked">Managed by your administrator.</span>` : nothing}
                <input
                    .value=${fallback?.socket_path ?? ""}
                    placeholder=${this.ssh?.systemSocketPath ?? ""}
                    ?disabled=${locked}
                    @change=${(ev: Event) =>
                        this._setFallback({
                            socket_path: (ev.target as HTMLInputElement).value.trim(),
                        })}
                />
            </label>
            <label class="row stacked">
                Extra passthrough hosts
                <span class="hint"
                    >One <code>known_hosts</code> line per host, e.g. the output of
                    <code>ssh-keyscan host.example.com</code>.</span
                >
                <textarea
                    rows="3"
                    .value=${fallback?.extra_passthrough_hosts?.join("\n") ?? ""}
                    ?disabled=${locked || !fallback?.socket_path}
                    @change=${(ev: Event) =>
                        this._setFallback({
                            extra_passthrough_hosts: (ev.target as HTMLTextAreaElement).value
                                .split("\n")
                                .map((l) => l.trim())
                                .filter(Boolean),
                        })}
                ></textarea>
            </label>
            ${this._switch(
                ["ssh", "builtin_passthrough_hosts"],
                "Pass through github.com and gitlab.com",
                "Send them straight to the fallback agent.",
                true,
            )}
        </section>`;
    }

    private _generalSection() {
        return html`<section class="section" id="general">
            <h2 class="section-title">General</h2>
            ${this._switch(
                ["telemetry", "update_check"],
                "Check for updates",
                "Look for new releases of authentik Agent.",
                true,
            )}
            ${this._switch(
                ["debug"],
                "Debug mode",
                "Log at trace level and show the Diagnostics page, for troubleshooting.",
                false,
            )}
        </section>`;
    }

    render() {
        return html`
            ${pageHeader(
                "Settings",
                "These settings apply to all profiles on this device.",
                this.error ? html`<span class="error">${this.error}</span>` : nothing,
            )}
            ${
                this.settings
                    ? html`<div class="layout">
                          <div class="column">
                              ${this._rememberSection()} ${this._sshSection()}
                              ${this._generalSection()} ${this._experimentalSection()}
                          </div>
                          <nav class="toc" aria-label="Settings sections">
                              ${SECTIONS.map(
                                  ([id, title]) =>
                                      html`<a
                                          href="#${id}"
                                          aria-current=${this.current === id}
                                          @click=${(ev: Event) => {
                                              ev.preventDefault();
                                              this._jump(id);
                                          }}
                                          >${title}</a
                                      >`,
                              )}
                          </nav>
                      </div>`
                    : nothing
            }
        `;
    }
}
