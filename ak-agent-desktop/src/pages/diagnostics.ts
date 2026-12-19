import "../elements/code-copy.js";
import {
    Check,
    CheckStatus,
    diagnosticLogs,
    diagnostics,
    Diagnostics,
    reregisterApp,
} from "../bridge.js";
import { chevron, pageHeader, pageStyles } from "../elements/page.js";

import { css, html, LitElement, nothing, TemplateResult } from "lit";
import { customElement, state } from "lit/decorators.js";

const BADGE: Record<CheckStatus, [string, string]> = {
    ok: ["success", "OK"],
    warning: ["warning", "Warning"],
    error: ["danger", "Error"],
};

interface LogSource {
    intro: string;
    /** Label of the switch adding the OS's related logs, if there are any. */
    system?: string;
}

function logSource(r: Diagnostics): LogSource {
    if (r.macos) {
        return {
            intro: "The last 15 minutes from authentik Agent, sysd and the PSSO extension.",
            system: "Include Apple's SSO framework",
        };
    }

    if (r.linux) {
        return {
            intro:
                "The last 15 minutes of sysd's and authentik Agent's journal. Users outside the " +
                "systemd-journal and adm groups only see their own processes.",
            system: "Include PAM and sshd (authpriv)",
        };
    }

    return {
        intro: "The last 15 minutes of the authentik event log, from sysd and the credential provider.",
    };
}

const yesNo = (v: boolean | undefined) => (v === undefined ? undefined : v ? "Yes" : "No");

function exists(ok: boolean, yes = "Exists", no = "Missing") {
    return html`<span class="badge ${ok ? "success" : "danger"}">${ok ? yes : no}</span>`;
}

/** Shown while debug is on: health checks and the state behind them, for troubleshooting. */
@customElement("ak-diagnostics")
export class DiagnosticsPage extends LitElement {
    static styles = [
        pageStyles,
        css`
            .wide {
                grid-column: 1 / -1;
            }
            .check {
                display: flex;
                align-items: baseline;
                gap: var(--ak-global--spacer--md);
                padding: var(--ak-global--spacer--sm) 0;
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            .check .badge {
                flex: 0 0 4.5rem;
                text-align: center;
            }
            .check .detail,
            .muted {
                color: var(--ak-global--color--ink--muted);
                overflow-wrap: anywhere;
            }
            dl {
                display: grid;
                grid-template-columns: max-content 1fr;
                gap: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
                margin: 0;
            }
            dt {
                color: var(--ak-global--color--ink--muted);
            }
            dd {
                margin: 0;
                overflow-wrap: anywhere;
            }
            table {
                width: 100%;
                border-collapse: collapse;
            }
            th,
            td {
                padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--sm)
                    var(--ak-global--spacer--xs) 0;
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                text-align: left;
                vertical-align: top;
                overflow-wrap: anywhere;
            }
            th,
            .nowrap {
                white-space: nowrap;
            }
            th {
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
                color: var(--ak-global--color--ink--muted);
            }
            h3 {
                margin: var(--ak-global--spacer--md) 0 var(--ak-global--spacer--xs);
                font-size: var(--ak-global--font-size--sm);
            }
            summary {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--xs);
                margin-top: var(--ak-global--spacer--md);
                cursor: pointer;
                list-style: none;
            }
            .actions {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            ak-code-copy {
                max-height: 28rem;
                overflow: auto;
            }
            .error {
                color: var(--ak-global--color--danger);
            }
        `,
    ];

    @state()
    private report?: Diagnostics;

    @state()
    private loading = false;

    @state()
    private error?: string;

    @state()
    private copied = false;

    @state()
    private logs?: string;

    @state()
    private logsLoading = false;

    @state()
    private systemLogs = false;

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        await this._refresh();
    }

    private async _refresh() {
        this.loading = true;

        try {
            this.report = await diagnostics();
            this.error = undefined;
        } catch (exc) {
            this.error = String(exc);
        } finally {
            this.loading = false;
        }
    }

    private async _copy() {
        const report = { generated: new Date().toISOString(), ...this.report };

        await navigator.clipboard.writeText(JSON.stringify(report, null, 2));
        this.copied = true;
        setTimeout(() => (this.copied = false), 1500);
    }

    private async _loadLogs() {
        this.logsLoading = true;

        try {
            this.logs =
                (await diagnosticLogs(this.systemLogs)) || "No log lines in the last 15 minutes.";
        } catch (exc) {
            this.logs = `Failed: ${exc}`;
        } finally {
            this.logsLoading = false;
        }
    }

    /** Outcome of the last check action, shown next to its button. */
    @state()
    private actionResult?: string;

    @state()
    private acting = false;

    private async _reregister() {
        this.acting = true;

        try {
            await reregisterApp();
            this.actionResult = "Done. Sign in again in the browser, then run the checks again.";
        } catch (exc) {
            this.actionResult = `Failed: ${exc}`;
        } finally {
            this.acting = false;
        }
    }

    private _action(c: Check) {
        if (c.action !== "reregister") return nothing;

        return html`<div class="actions">
            <button @click=${this._reregister} ?disabled=${this.acting}>
                ${this.acting ? "Re-registering..." : "Re-register app"}
            </button>
            ${this.actionResult ?? nothing}
        </div>`;
    }

    private _checks(r: Diagnostics) {
        const failing = r.checks.filter((c) => c.status !== "ok").length;

        return html`<section class="section wide">
            <h2 class="section-title">
                Checks
                <span class="badge ${failing ? "warning" : "success"}"
                    >${failing ? `${failing} need attention` : "All passed"}</span
                >
            </h2>
            ${r.checks.map((c) => {
                const [cls, label] = BADGE[c.status];

                return html`<div class="check">
                    <span class="badge ${cls}">${label}</span>
                    <span
                        >${c.title} <span class="detail">${c.detail}</span>${this._action(c)}</span
                    >
                </div>`;
            })}
        </section>`;
    }

    private _list(items: [string, unknown][]) {
        return html`<dl>
            ${items.map(
                ([k, v]) =>
                    html`<dt>${k}</dt>
                        <dd>
                            ${v === undefined || v === "" ? html`<span class="muted">-</span>` : v}
                        </dd>`,
            )}
        </dl>`;
    }

    private _card(title: string, body: TemplateResult, wide = false) {
        return html`<section class="section ${wide ? "wide" : ""}">
            <h2 class="section-title">${title}</h2>
            ${body}
        </section>`;
    }

    private _domains(r: Diagnostics) {
        if (r.domainsError) return html`<p class="error">${r.domainsError}</p>`;

        if (!r.domains.length) return html`<p class="muted">Not joined to a domain.</p>`;

        return html`<table>
            <tr>
                <th>Name</th>
                <th>URL</th>
                <th>State</th>
                <th>Clock skew</th>
            </tr>
            ${r.domains.map(
                (d) =>
                    html`<tr>
                        <td>${d.name}</td>
                        <td>${d.url}</td>
                        <td>
                            ${d.active ? "Active" : "Inactive"},
                            ${d.healthy ? "healthy" : "unhealthy"}${d.managed ? ", managed" : ""}
                        </td>
                        <td>
                            ${
                                d.reachError
                                    ? html`<span class="error">${d.reachError}</span>`
                                    : `${d.clockSkewSecs ?? "?"}s`
                            }
                        </td>
                    </tr>`,
            )}
        </table>`;
    }

    private _dpop(r: Diagnostics) {
        if (!r.dpop.length) return html`<p class="muted">No profiles.</p>`;

        return html`<table>
            <tr>
                <th>Profile</th>
                <th>Key</th>
                <th>Storage</th>
                <th>Thumbprint</th>
            </tr>
            ${r.dpop.map(
                (k) =>
                    html`<tr>
                        <td>${k.profile}</td>
                        <td>
                            ${
                                k.backend === "none"
                                    ? html`<span class="muted">Not bound</span>`
                                    : k.backend === "hardware"
                                      ? "Hardware"
                                      : "Software"
                            }
                        </td>
                        <td>
                            ${
                                k.error
                                    ? html`<span class="error">${k.error}</span>`
                                    : k.storage
                                      ? html`${k.storage}
                                            <span
                                                class="badge ${k.hardwareProtected ? "success" : "warning"}"
                                                >${k.hardwareProtected ? "Hardware-protected" : "Not hardware-protected"}</span
                                            >`
                                      : html`<span class="muted">-</span>`
                            }
                        </td>
                        <td>
                            ${k.thumbprint ? html`<code>${k.thumbprint}</code>` : html`<span class="muted">-</span>`}
                        </td>
                    </tr>`,
            )}
        </table>`;
    }

    private _platformSso(r: Diagnostics) {
        const mac = r.macos;

        if (!mac) return nothing;
        const { device, login, user, tokens } = mac.platformSso;
        const userLogin = user?.userLoginConfiguration as Record<string, unknown> | undefined;

        return this._card(
            "Platform SSO",
            html`${mac.errors.map((e) => html`<p class="error">${e}</p>`)}
                ${this._list([
                    ["MDM enrollment", mac.mdm["MDM enrollment"]],
                    ["Enrolled via DEP", mac.mdm["Enrolled via DEP"]],
                    ["MDM server", mac.mdm["MDM server"]],
                    ["Extension", device?.extensionIdentifier],
                    [
                        "Device registered",
                        device ? String(device.registrationCompleted) : undefined,
                    ],
                    ["Login type", device?.loginType],
                    ["Token endpoint", login?.tokenEndpointURL],
                    ["Issuer", login?.issuer],
                    ["User state", user?.state],
                    ["Login user name", userLogin?.loginUserName],
                    ["Last login", user?.lastLoginDate],
                    ["SSO tokens received", tokens?.received],
                    [
                        "SSO tokens expire",
                        tokens?.expiration &&
                            html`${tokens.expiration}
                            ${tokens.expired ? html`<span class="badge warning">Expired</span>` : nothing}`,
                    ],
                ])}
                <h3>Registered PSSO extensions</h3>
                <table>
                    <tr>
                        <th>Identifier</th>
                        <th>Version</th>
                        <th>Path</th>
                    </tr>
                    ${mac.extensions.map(
                        (e) =>
                            html`<tr>
                                <td>
                                    ${e.identifier}
                                    ${e.enabled === false ? html`<span class="badge danger">Off</span>` : nothing}
                                </td>
                                <td class="nowrap">${e.version}</td>
                                <td>${e.path}</td>
                            </tr>`,
                    )}
                </table>
                <details>
                    <summary>${chevron} Full configuration, without keys and tokens</summary>
                    <ak-code-copy
                        .text=${JSON.stringify({ device, login, user, tokens }, null, 2)}
                    ></ak-code-copy>
                </details>`,
            true,
        );
    }

    private _esso(r: Diagnostics) {
        if (!r.macos) return nothing;
        const esso = r.macos.esso;

        return this._card(
            "Extensible SSO",
            esso
                ? html`<p class="intro">
                          Which sign-ins macOS hands to the extension, so browsers and apps use the
                          device's session.
                      </p>
                      ${this._list([
                          ["Extension", esso.extensionIdentifier],
                          ["Team", esso.teamIdentifier],
                          ["Type", esso.type],
                          ["URLs", esso.urls.join(", ")],
                          ["Associated domains", esso.associatedDomains.join(", ")],
                          ["MDM authentik URL", esso.managedUrl],
                      ])}`
                : html`<p class="muted">No Extensible SSO profile is installed.</p>`,
        );
    }

    private _linux(r: Diagnostics) {
        const linux = r.linux;

        if (!linux) return nothing;

        const module = (m: typeof linux.nssModule) =>
            m.path
                ? html`<code>${m.path}</code>`
                : html`${exists(false, "", "Not installed")}
                      <span class="muted">Looked in ${m.searched.join(", ")}</span>`;

        return this._card(
            "NSS and PAM",
            html`${linux.errors.map((e) => html`<p class="error">${e}</p>`)}
                ${this._list([
                    ["sysd service", linux.sysdUnit],
                    ["NSS module", module(linux.nssModule)],
                    ["PAM module", module(linux.pamModule)],
                    ["Current user", linux.currentUser],
                    ["Is an authentik user", yesNo(linux.directory?.currentUserListed)],
                    [
                        "Directory",
                        linux.directory &&
                            `${linux.directory.users} users, ${linux.directory.groups} groups`,
                    ],
                ])}
                <h3>/etc/nsswitch.conf</h3>
                <table>
                    ${["passwd", "group", "shadow"].map(
                        (db) =>
                            html`<tr>
                                <td class="nowrap">${db}</td>
                                <td><code>${linux.nsswitch[db] ?? ""}</code></td>
                            </tr>`,
                    )}
                </table>
                <h3>PAM services using pam_authentik.so</h3>
                ${
                    linux.pamServices.length
                        ? html`<table>
                              <tr>
                                  <th>Service</th>
                                  <th>Used for</th>
                              </tr>
                              ${linux.pamServices.map(
                                  (s) =>
                                      html`<tr>
                                          <td><code>/etc/pam.d/${s.service}</code></td>
                                          <td>${s.types.join(", ")}</td>
                                      </tr>`,
                              )}
                          </table>`
                        : html`<p class="muted">None.</p>`
                }`,
            true,
        );
    }

    private _windows(r: Diagnostics) {
        const win = r.windows;

        if (!win) return nothing;
        const cp = win.credentialProvider;
        const caps = win.cachedCapabilities;

        return this._card(
            "Credential provider",
            html`${this._list([
                    ["Registered", yesNo(!!cp)],
                    ["DLL", cp?.dll && html`<code>${cp.dll}</code>`],
                    [
                        "Missing files",
                        cp?.missing.length
                            ? html`<span class="error">${cp.missing.join(", ")}</span>`
                            : undefined,
                    ],
                    ["Disabled", yesNo(cp?.disabled)],
                    ["Excluded by policy", yesNo(cp?.excludedByPolicy)],
                    ["WebView2 runtime", win.webview2 ?? exists(false, "", "Not installed")],
                    ["Cached: interactive sign-in", yesNo(caps?.interactiveAuthAvailable)],
                    ["Cached: debug", yesNo(caps?.debug)],
                ])}
                <h3>Browser extension hosts</h3>
                <table>
                    ${win.nativeHosts.map(
                        (h) =>
                            html`<tr>
                                <td class="nowrap">${h.browser}</td>
                                <td>
                                    ${h.manifest ? html`<code>${h.manifest}</code>` : html`<span class="muted">Not registered</span>`}
                                </td>
                                <td>${h.manifest ? exists(h.exists) : nothing}</td>
                            </tr>`,
                    )}
                </table>`,
            true,
        );
    }

    private _logs(r: Diagnostics) {
        const source = logSource(r);

        return this._card(
            "Recent logs",
            html`<p class="intro">${source.intro}</p>
                <div class="actions">
                    ${
                        source.system
                            ? html`<label
                                  ><input
                                      type="checkbox"
                                      .checked=${this.systemLogs}
                                      @change=${(ev: Event) =>
                                          (this.systemLogs = (
                                              ev.target as HTMLInputElement
                                          ).checked)}
                                  />
                                  ${source.system}</label
                              >`
                            : nothing
                    }
                    <button @click=${this._loadLogs} ?disabled=${this.logsLoading}>
                        ${this.logsLoading ? "Loading..." : this.logs ? "Reload" : "Load logs"}
                    </button>
                </div>
                ${this.logs ? html`<ak-code-copy .text=${this.logs}></ak-code-copy>` : nothing}`,
            true,
        );
    }

    render() {
        const r = this.report;

        return html`
            ${pageHeader(
                "Diagnostics",
                "Status details for troubleshooting. Key material and tokens are left out, so the report can be shared.",
                html`${this.error ? html`<span class="error">${this.error}</span>` : nothing}
                    <button @click=${this._refresh} ?disabled=${this.loading}>
                        ${this.loading ? "Checking..." : "Run again"}
                    </button>
                    <button @click=${this._copy} ?disabled=${!r}>
                        ${this.copied ? "Copied" : "Copy report"}
                    </button>`,
            )}
            ${
                r
                    ? html`<div class="grid">
                          ${this._checks(r)}
                          ${this._card(
                              "This app",
                              this._list([
                                  ["Version", r.app.version],
                                  ["Build", r.app.debugBuild ? "Debug" : "Release"],
                                  ["OS", r.app.os],
                                  ["Executable", r.app.executable],
                              ]),
                          )}
                          ${this._card(
                              "sysd",
                              this._list([
                                  ["Version", r.sysd.version],
                                  ["Server version", r.sysd.serverVersion],
                                  ["Capabilities", r.sysd.capabilities.join(", ")],
                                  [
                                      "Error",
                                      r.sysd.error &&
                                          html`<span class="error">${r.sysd.error}</span>`,
                                  ],
                              ]),
                          )}
                          ${this._card("Domains", this._domains(r), true)}
                          ${this._card("DPoP keys", this._dpop(r), true)} ${this._platformSso(r)}
                          ${this._esso(r)} ${this._linux(r)} ${this._windows(r)}
                          ${this._card(
                              "Files and sockets",
                              html`<table>
                                  ${r.paths.map(
                                      (p) =>
                                          html`<tr>
                                              <td>${p.label}</td>
                                              <td><code>${p.path}</code></td>
                                              <td>
                                                  <span
                                                      class="badge ${p.exists ? "success" : "muted"}"
                                                      >${p.exists ? "Exists" : "Missing"}</span
                                                  >
                                              </td>
                                          </tr>`,
                                  )}
                              </table>`,
                              true,
                          )}
                          ${this._logs(r)}
                      </div>`
                    : nothing
            }
        `;
    }
}
