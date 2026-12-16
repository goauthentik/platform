import { Domain, joinDomain, leaveDomain, listDomains } from "../bridge.js";
import { emptyState, pageHeader, pageStyles } from "../elements/page.js";
import { hostOf } from "./profile-status.js";

import enterpriseIcon from "@carbon/icons/svg/32/enterprise.svg?raw";
import { openUrl } from "@tauri-apps/plugin-opener";

import { css, html, LitElement, nothing } from "lit";
import { customElement, query, state } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

/** The domain this device is joined to, and joining and leaving it. Both need an administrator. */
@customElement("ak-domains")
export class Domains extends LitElement {
    static styles = [
        pageStyles,
        css`
            .domain {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--md);
            }
            .icon {
                display: grid;
                place-items: center;
                width: 52px;
                height: 52px;
                border-radius: 50%;
                flex-shrink: 0;
                background: var(--ak-global--color--surface--muted);
                color: var(--ak-global--color--ink--muted);
            }
            .icon svg {
                width: 28px;
                height: 28px;
                fill: currentColor;
            }
            .who {
                flex: 1;
                min-width: 0;
            }
            .who h2 {
                margin: 0;
                font-family: var(--ak-global--font-family--heading);
                font-size: var(--ak-global--font-size--lg);
            }
            .meta {
                color: var(--ak-global--color--ink--muted);
                overflow-wrap: anywhere;
            }
            .badges {
                display: flex;
                gap: var(--ak-global--spacer--xs);
                margin-top: var(--ak-global--spacer--xs);
            }
            .domain-actions {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            button.danger {
                color: var(--ak-global--color--danger);
            }
            dl {
                display: grid;
                grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr));
                gap: var(--ak-global--spacer--md);
                margin: var(--ak-global--spacer--md) 0 0;
                padding-top: var(--ak-global--spacer--md);
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            dt {
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
                text-transform: uppercase;
                letter-spacing: 0.05em;
                color: var(--ak-global--color--ink--muted);
            }
            dd {
                margin: 2px 0 0;
                overflow-wrap: anywhere;
            }
            dialog {
                width: min(
                    var(--ak-global--breakpoint--sm),
                    calc(100vw - 2 * var(--ak-global--gutter))
                );
                padding: var(--ak-global--spacer--lg);
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--surface);
                color: var(--ak-global--color--ink);
                font-size: var(--ak-global--font-size--sm);
                text-align: start;
            }
            dialog::backdrop {
                background: var(--ak-global--color--scrim--light);
            }
            dialog h2 {
                font-family: var(--ak-global--font-family--heading);
                font-size: var(--ak-global--font-size--sm);
                font-weight: var(--ak-global--font-weight--semi-bold);
                text-transform: uppercase;
                letter-spacing: 0.05em;
                margin: 0 0 var(--ak-global--spacer--md);
            }
            label {
                display: block;
                margin-bottom: var(--ak-global--spacer--sm);
                font-size: var(--ak-global--font-size--xs);
                font-weight: var(--ak-global--font-weight--semi-bold);
            }
            input {
                display: block;
                width: 100%;
                box-sizing: border-box;
                margin-top: var(--ak-global--spacer--xs);
                padding: var(--ak-global--spacer--form-element) var(--ak-global--spacer--sm);
                font: inherit;
                font-weight: var(--ak-global--font-weight--normal);
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--surface--muted);
                color: var(--ak-global--color--ink);
            }
            .dialog-actions {
                display: flex;
                justify-content: flex-end;
                gap: var(--ak-global--spacer--sm);
                margin-top: var(--ak-global--spacer--md);
            }
            button.secondary {
                background: transparent;
                color: var(--ak-global--color--ink);
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            .error {
                margin: var(--ak-global--spacer--sm) 0 0;
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--danger);
            }
        `,
    ];

    @state()
    private domains?: Domain[];

    @state()
    private busy = false;

    @state()
    private error?: string;

    /** Set after the first click on Leave; the second click leaves. */
    @state()
    private confirmLeave = false;

    @query("form")
    private form!: HTMLFormElement;

    @query("dialog")
    private dialog!: HTMLDialogElement;

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        await this._refresh();
    }

    private async _refresh() {
        try {
            this.domains = await listDomains();
        } catch (exc) {
            this.domains = [];
            this.error = String(exc);
        }
    }

    private async _run(action: () => Promise<void>) {
        this.busy = true;
        this.error = undefined;

        try {
            await action();
            await this._refresh();

            return true;
        } catch (exc) {
            this.error = String(exc);

            return false;
        } finally {
            this.busy = false;
        }
    }

    private async _join(ev: SubmitEvent) {
        ev.preventDefault();
        const data = new FormData(this.form);

        const joined = await this._run(() =>
            joinDomain(
                data.get("name") as string,
                data.get("authentikUrl") as string,
                data.get("token") as string,
            ),
        );

        if (!joined) return;

        this.form.reset();
        this.dialog.close();
    }

    private _leave(d: Domain) {
        if (!this.confirmLeave) {
            this.confirmLeave = true;

            return;
        }

        this.confirmLeave = false;
        this._run(() => leaveDomain(d.name));
    }

    private _health(d: Domain) {
        if (d.healthy === undefined) return nothing;

        return d.healthy
            ? html`<span class="badge success">Healthy</span>`
            : html`<span class="badge danger">Unhealthy</span>`;
    }

    private _leaveLabel() {
        if (this.busy) return "Waiting for an administrator…";

        return this.confirmLeave ? "Click again to leave" : "Leave";
    }

    private _domain(d: Domain) {
        return html`<section class="section" aria-label="Domain ${d.name}">
            <div class="domain">
                <span class="icon">${unsafeHTML(enterpriseIcon)}</span>
                <div class="who">
                    <h2>${d.name}</h2>
                    <div class="meta">${hostOf(d.url)}</div>
                    <div class="badges">
                        ${this._health(d)}
                        ${d.managed ? html`<span class="badge muted">Managed</span>` : nothing}
                    </div>
                </div>
                <div class="domain-actions">
                    <button @click=${() => openUrl(d.url)}>Open authentik</button>
                    <button
                        class="danger"
                        ?disabled=${this.busy || d.managed}
                        title=${d.managed ? "Managed by your organization" : ""}
                        @click=${() => this._leave(d)}
                        @blur=${() => (this.confirmLeave = false)}
                    >
                        ${this._leaveLabel()}
                    </button>
                </div>
            </div>
            <dl>
                <div>
                    <dt>Server</dt>
                    <dd>${d.url}</dd>
                </div>
                <div>
                    <dt>Logins</dt>
                    <dd>Users of ${d.name} can log in to this device</dd>
                </div>
            </dl>
            ${this.error ? html`<p class="error">${this.error}</p>` : nothing}
        </section>`;
    }

    private _openJoin() {
        this.error = undefined;
        this.dialog.showModal();
    }

    private _joinDialog() {
        return html`<dialog @cancel=${(ev: Event) => this.busy && ev.preventDefault()}>
            <h2>Join domain</h2>
            <form @submit=${this._join}>
                <label>
                    Name
                    <input
                        name="name"
                        required
                        pattern="[a-zA-Z0-9][a-zA-Z0-9\\-]*"
                        placeholder="ak"
                        ?disabled=${this.busy}
                    />
                </label>
                <label>
                    authentik URL
                    <input
                        name="authentikUrl"
                        type="url"
                        required
                        placeholder="https://authentik.company"
                        ?disabled=${this.busy}
                    />
                </label>
                <label>
                    Enrollment token
                    <input
                        name="token"
                        type="password"
                        required
                        autocomplete="off"
                        ?disabled=${this.busy}
                    />
                </label>
                ${this.error ? html`<p class="error">${this.error}</p>` : nothing}
                <div class="dialog-actions">
                    <button
                        type="button"
                        class="secondary"
                        ?disabled=${this.busy}
                        @click=${() => this.dialog.close()}
                    >
                        Cancel
                    </button>
                    <button type="submit" ?disabled=${this.busy}>
                        ${this.busy ? "Waiting for an administrator…" : "Join"}
                    </button>
                </div>
            </form>
        </dialog>`;
    }

    render() {
        if (!this.domains) return nothing;

        // ponytail: a device is joined to one domain in practice; with more, show the active one.
        const domain = this.domains.find((d) => d.active) ?? this.domains[0];

        return html`
            ${pageHeader(
                "Domain",
                "The authentik instance this device is joined to, which manages logins to it. Joining or leaving asks for an administrator.",
            )}
            ${
                domain
                    ? this._domain(domain)
                    : html`<div class="section">
                          ${emptyState(
                              enterpriseIcon,
                              "Not joined to a domain",
                              "Your authentik administrator can give you an enrollment token for this device.",
                              html`<button @click=${this._openJoin}>Join domain</button>`,
                          )}
                      </div>`
            }
            ${this._joinDialog()}
        `;
    }
}
