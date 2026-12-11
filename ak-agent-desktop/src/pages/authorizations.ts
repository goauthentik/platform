import {
    AuthOutcome,
    AuthRecord,
    CallerProcess,
    CodeSignature,
    type profile,
    recentAuthorizations,
} from "../bridge.js";
import "../elements/profile-setup.js";

import { chevron, emptyState, pageHeader, pageStyles } from "../elements/page.js";

import checkmarkIcon from "@carbon/icons/svg/32/checkmark.svg?raw";
import closeIcon from "@carbon/icons/svg/32/close.svg?raw";
import securityIcon from "@carbon/icons/svg/32/security.svg?raw";
import warningIcon from "@carbon/icons/svg/32/warning.svg?raw";
import { platform } from "@tauri-apps/plugin-os";

import { css, html, LitElement, nothing } from "lit";
import { customElement, property, state } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

const RESULT_ICONS: Record<AuthOutcome, string> = {
    allowed: checkmarkIcon,
    denied: closeIcon,
    failed: warningIcon,
};

const LABELS: Record<AuthOutcome, string> = {
    allowed: "Allowed",
    denied: "Denied",
    failed: "Failed",
};

/** Executable name of a command line, e.g. `claude` for `/usr/local/bin/claude --resume`. */
function exeName(cmdline: string): string {
    return cmdline.split(" ")[0].split(/[/\\]/).pop() || cmdline;
}

/** Only macOS and Windows report code signatures. */
const SIGNATURES = ["macos", "windows"].includes(platform());

function signatureLabel(sig: CodeSignature | null): { label: string; cls: string } | null {
    if (!sig) return SIGNATURES ? { label: "Unsigned", cls: "unsigned" } : null;

    if (!sig.valid) return { label: "Invalid signature", cls: "denied" };

    return { label: "Signed", cls: "allowed" };
}

@customElement("ak-authorizations")
export class Authorizations extends LitElement {
    static styles = [
        pageStyles,
        css`
            .card {
                background: var(--ak-global--color--surface);
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                border-radius: var(--ak-global--radius--sm);
                overflow: hidden;
            }
            .meta {
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--ink--muted);
                overflow: hidden;
                text-overflow: ellipsis;
                white-space: nowrap;
            }
            .filters .count {
                opacity: 0.75;
                font-variant-numeric: tabular-nums;
            }
            .allowed {
                --badge: var(--ak-global--color--success);
            }
            .denied,
            .failed {
                --badge: var(--ak-global--color--danger);
            }
            ul {
                list-style: none;
                margin: 0;
                padding: 0;
            }
            li {
                border-bottom: var(--ak-global--border-width--sm) solid
                    var(--ak-global--color--border);
                user-select: text;
            }
            li:last-child {
                border-bottom: none;
            }
            /* Result, requested by, action and target, [profile,] decision, time, chevron. */
            .card {
                --columns: 1.75rem minmax(0, 1.2fr) minmax(0, 1.5fr) minmax(0, 1fr) 6rem
                    var(--ak-global--icon--font-size--md);
            }
            .card.with-profile {
                --columns: 1.75rem minmax(0, 1.2fr) minmax(0, 1.5fr) minmax(0, 0.6fr) minmax(0, 1fr)
                    6rem var(--ak-global--icon--font-size--md);
            }
            .head,
            summary {
                display: grid;
                grid-template-columns: var(--columns);
                align-items: center;
                gap: var(--ak-global--spacer--md);
                padding: var(--ak-global--spacer--sm) var(--ak-global--spacer--lg);
            }
            .head {
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
                text-transform: uppercase;
                letter-spacing: 0.08em;
                color: var(--ak-global--color--ink--muted);
                border-bottom: var(--ak-global--border-width--sm) solid
                    var(--ak-global--color--border);
            }
            summary {
                list-style: none;
                cursor: pointer;
            }
            .result {
                display: flex;
                align-items: center;
                justify-content: center;
                width: 1.75rem;
                height: 1.75rem;
                border-radius: 50%;
                background: color-mix(in oklch, var(--badge) 15%, transparent);
            }
            .result svg {
                width: var(--ak-global--icon--font-size--md);
                height: var(--ak-global--icon--font-size--md);
                fill: var(--badge);
            }
            .tile {
                display: flex;
                align-items: center;
                justify-content: center;
                width: 2rem;
                height: 2rem;
                flex-shrink: 0;
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--surface--muted);
                font-family: var(--ak-global--font-family--code);
                font-size: var(--ak-global--font-size--xs);
            }
            .decision {
                display: flex;
                flex-direction: column;
                align-items: flex-start;
                gap: var(--ak-global--spacer--xs);
            }
            .decision .badges {
                display: flex;
                flex-wrap: wrap;
                gap: var(--ak-global--spacer--xs);
            }
            summary::-webkit-details-marker {
                display: none;
            }
            summary:hover,
            details[open] summary {
                background: var(--ak-global--color--surface--muted);
            }
            .app {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            .app img {
                width: 2rem;
                height: 2rem;
                flex-shrink: 0;
            }
            .unsigned,
            .warning,
            .agent {
                --badge: var(--ak-global--color--warning--deep);
            }
            .details {
                padding: var(--ak-global--spacer--sm) var(--ak-global--spacer--lg)
                    var(--ak-global--spacer--md);
            }
            .request {
                display: grid;
                grid-template-columns: max-content minmax(0, 1fr);
                gap: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
                margin: 0 0 var(--ak-global--spacer--sm);
            }
            .request dd {
                margin: 0;
                overflow-wrap: anywhere;
            }
            .notice {
                margin: 0 0 var(--ak-global--spacer--sm);
                color: var(--ak-global--color--warning--deep);
            }
            .chain {
                border-left: var(--ak-global--border-width--sm) solid
                    var(--ak-global--color--border);
            }
            .process {
                padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
            }
            .process-head {
                display: flex;
                flex-wrap: wrap;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            .process .meta code {
                user-select: all;
            }
            .primary {
                overflow: hidden;
                text-overflow: ellipsis;
                white-space: nowrap;
            }
            code {
                font-family: var(--ak-global--font-family--code);
                font-size: var(--ak-global--font-size--xs);
            }
            .time {
                text-align: right;
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--ink--muted);
                white-space: nowrap;
            }
        `,
    ];

    @property({ attribute: false })
    profile?: profile;

    /** Show which profile each request was for, when there's more than one. */
    @property({ attribute: false })
    showProfile = false;

    /** Mock data is shown, so don't replace it on refresh. Development builds only. */
    @state()
    private mock = false;

    @state()
    private filter: "all" | "allowed" | "denied" = "all";

    @state()
    private records?: AuthRecord[];

    private _refresh = async () => {
        if (this.mock) return;
        this.records = await recentAuthorizations();
    };

    private async _mock() {
        if (!import.meta.env.DEV) return;
        const { mockAuthorizations } = await import("./authorizations-mock.js");

        this.mock = true;
        this.records = mockAuthorizations();
        this.showProfile = true;
    }

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        window.addEventListener("focus", this._refresh);
        await this._refresh();
    }

    disconnectedCallback(): void {
        super.disconnectedCallback();
        window.removeEventListener("focus", this._refresh);
    }

    private _setup() {
        return html`<div class="card">
            ${emptyState(
                securityIcon,
                "Connect to authentik",
                "Set up a profile to sign in to your authentik instance. Apps on this device can " +
                    "then request access to your account, and every request shows up here.",
                html`<ak-profile-setup></ak-profile-setup>`,
            )}
        </div>`;
    }

    private _filters() {
        const all = this.records ?? [];
        const denied = all.filter((r) => r.outcome !== "allowed").length;

        const filters = [
            ["all", "All", all.length],
            ["allowed", "Allowed", all.length - denied],
            ["denied", "Denied", denied],
        ] as const;

        return html`<div class="filters" role="group" aria-label="Filter by result">
            ${filters.map(
                ([id, label, count]) =>
                    html`<button
                        aria-pressed=${this.filter === id}
                        @click=${() => (this.filter = id)}
                    >
                        ${label} <span class="count">${count}</span>
                    </button>`,
            )}
        </div>`;
    }

    private _signature(sig: CodeSignature | null) {
        const s = signatureLabel(sig);

        if (!s) return nothing;

        const title = [sig?.signer, sig?.teamId && `Team ${sig.teamId}`, sig?.identifier]
            .filter(Boolean)
            .join("\n");

        return html`<span class="badge ${s.cls}" title=${title}>${s.label}</span>`;
    }

    private _process(p: CallerProcess) {
        return html`<div class="process">
            <div class="process-head">
                <strong>${p.name}</strong>
                <span class="meta">PID ${p.pid}${p.user ? ` · ${p.user}` : ""}</span>
                ${this._signature(p.signature)}
            </div>
            ${p.signature?.signer ? html`<div class="meta">${p.signature.signer}</div>` : nothing}
            <div class="meta" title=${p.cmdline}><code>${p.cmdline || p.exe}</code></div>
        </div>`;
    }

    private _requestDetails(r: AuthRecord) {
        if (!r.details?.length) return nothing;

        return html`<dl class="request">
            ${r.details.map(
                (d) =>
                    html`<dt>${d.label}</dt>
                        <dd><code>${d.value}</code></dd>`,
            )}
        </dl>`;
    }

    private _details(r: AuthRecord) {
        const c = r.caller;

        if (!c)
            return html`<div class="details">
                ${this._requestDetails(r)}
                <div class="meta">No details about the caller.</div>
            </div>`;

        return html`<div class="details">
            ${this._requestDetails(r)}
            ${c.unverified ? html`<p class="notice">Unverified: ${c.unverified}.</p>` : nothing}
            ${
                c.detached
                    ? html`<p class="notice">
                          Started by a process that has since exited, so the app it came from is
                          unknown.
                      </p>`
                    : nothing
            }
            ${
                c.aiAgent
                    ? html`<p class="meta">
                              Requested by the AI agent
                              ${c.aiAgent.name}${
                                  c.aiAgent.session
                                      ? html`, session <code>${c.aiAgent.session}</code>`
                                      : nothing
                              }.
                          </p>
                          ${
                              c.aiAgent.vendorSigned === false
                                  ? html`<p class="notice">
                                        This process is named like ${c.aiAgent.name} but isn't
                                        signed by its vendor.
                                    </p>`
                                  : nothing
                          }`
                    : nothing
            }
            ${
                c.app
                    ? html`<div class="meta">
                          ${c.app.bundleId ? html`<code>${c.app.bundleId}</code> · ` : nothing}
                          <code>${c.app.path}</code>
                      </div>`
                    : nothing
            }
            <div class="chain">${[...c.chain].reverse().map((p) => this._process(p))}</div>
        </div>`;
    }

    private _row(r: AuthRecord) {
        const cmdline = r.parentCmdline ?? r.cmdline;
        const app = r.caller?.app;
        const appProcess = r.caller?.chain.find((p) => p.pid === app?.pid);
        const name = app?.name ?? (cmdline ? exeName(cmdline) : "Unknown process");

        return html`<li>
            <details>
                <summary>
                    <span class="result ${r.outcome}" role="img" aria-label=${LABELS[r.outcome]}>
                        ${unsafeHTML(RESULT_ICONS[r.outcome])}
                    </span>
                    <div class="app">
                        ${
                            app?.icon
                                ? html`<img src=${app.icon} alt="" />`
                                : html`<span class="tile" aria-hidden="true"
                                      >${name.slice(0, 2)}</span
                                  >`
                        }
                        <div class="primary">
                            ${name}
                            <div class="meta">PID ${r.pid}</div>
                        </div>
                    </div>
                    <div class="primary" title=${r.target}>
                        ${r.action}
                        <div class="meta"><code>${r.target}</code></div>
                    </div>
                    ${this.showProfile ? html`<div class="primary">${r.profile ?? "—"}</div>` : nothing}
                    <div class="decision">
                        <span class="badges">
                            ${appProcess ? this._signature(appProcess.signature) : nothing}
                            ${
                                r.caller?.aiAgent
                                    ? html`<span class="badge agent"
                                          >${r.caller.aiAgent.name}</span
                                      >`
                                    : nothing
                            }
                            ${
                                r.caller?.unverified
                                    ? html`<span class="badge warning">Unverified</span>`
                                    : nothing
                            }
                            ${
                                r.caller?.detached
                                    ? html`<span class="badge warning">Detached</span>`
                                    : nothing
                            }
                        </span>
                        <span class="meta"
                            >${
                                r.outcome === "failed"
                                    ? "Prompt failed"
                                    : r.cached
                                      ? "Remembered"
                                      : "Prompted"
                            }</span
                        >
                    </div>
                    <div class="time" title=${r.time.toLocaleString()}>
                        ${r.time.toLocaleTimeString()}
                    </div>
                    ${chevron}
                </summary>
                ${this._details(r)}
            </details>
        </li>`;
    }

    render() {
        const records = this.records?.filter(
            (r) =>
                this.filter === "all" || (this.filter === "allowed") === (r.outcome === "allowed"),
        );

        return html`
            ${pageHeader(
                "Authorizations",
                "Requests by other processes to use your account since authentik Agent was started.",
                html`${
                        import.meta.env.DEV
                            ? html`<button @click=${this._mock}>Fill with mock data</button>`
                            : nothing
                    }
                    <button
                        @click=${() => {
                            this.mock = false;
                            this._refresh();
                        }}
                    >
                        Refresh
                    </button>`,
            )}
            ${
                this.profile
                    ? html`${this._filters()}
                          <div class="card ${this.showProfile ? "with-profile" : ""}">
                              ${
                                  records?.length
                                      ? html`<div class="head" aria-hidden="true">
                                                <span></span>
                                                <span>Requested by</span>
                                                <span>Action · target</span>
                                                ${this.showProfile ? html`<span>Profile</span>` : nothing}
                                                <span>Decision</span>
                                                <span style="text-align: right">Time</span>
                                                <span></span>
                                            </div>
                                            <ul>
                                                ${records.map((r) => this._row(r))}
                                            </ul>`
                                      : emptyState(
                                            securityIcon,
                                            "No authorizations yet",
                                            "When an app on this device asks to use your account, it shows up here.",
                                        )
                              }
                          </div>`
                    : this._setup()
            }
        `;
    }
}
