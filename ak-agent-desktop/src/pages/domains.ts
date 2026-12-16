import { Domain, joinDomain, leaveDomain, listDomains } from "../bridge.js";
import { emptyState, pageHeader, pageStyles } from "../elements/page.js";

import enterpriseIcon from "@carbon/icons/svg/32/enterprise.svg?raw";

import { css, html, LitElement, nothing } from "lit";
import { customElement, query, state } from "lit/decorators.js";

/** The domains this device is joined to, and joining and leaving them. Both need an administrator. */
@customElement("ak-domains")
export class Domains extends LitElement {
    static styles = [
        pageStyles,
        css`
            .domains {
                margin: 0;
                padding: 0;
                list-style: none;
            }
            .domains li {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
                padding: var(--ak-global--spacer--sm) 0;
                border-top: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            }
            .domains .name {
                flex: 1;
                min-width: 0;
            }
            .domains .url {
                display: block;
                font-size: var(--ak-global--font-size--xs);
                color: var(--ak-global--color--ink--muted);
                word-break: break-all;
            }
            form {
                display: grid;
                gap: var(--ak-global--spacer--sm);
            }
            label {
                display: block;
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
            form button {
                justify-self: end;
            }
            .error {
                margin: 0;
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

    @query("form")
    private form!: HTMLFormElement;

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

        if (joined) this.form.reset();
    }

    private _leave(d: Domain) {
        if (!confirm(`Leave ${d.name}? Its users will no longer be able to log in to this device.`))
            return;

        this._run(() => leaveDomain(d.name));
    }

    private _health(d: Domain) {
        if (d.healthy === undefined) return nothing;

        return d.healthy
            ? html`<span class="badge success">Healthy</span>`
            : html`<span class="badge danger">Unhealthy</span>`;
    }

    private _list(domains: Domain[]) {
        if (!domains.length) {
            return emptyState(
                enterpriseIcon,
                "Not joined to a domain",
                "Join one below to log in to this device with authentik.",
            );
        }

        return html`<ul class="domains">
            ${domains.map(
                (d) =>
                    html`<li>
                        <span class="name">
                            <strong>${d.name}</strong>
                            <span class="url">${d.url}</span>
                        </span>
                        ${d.active ? html`<span class="badge primary">Active</span>` : nothing}
                        ${d.managed ? html`<span class="badge muted">Managed</span>` : nothing}
                        ${this._health(d)}
                        <button
                            ?disabled=${this.busy || d.managed}
                            title=${d.managed ? "Managed by your organization" : ""}
                            @click=${() => this._leave(d)}
                        >
                            Leave
                        </button>
                    </li>`,
            )}
        </ul>`;
    }

    render() {
        if (!this.domains) return nothing;

        return html`
            ${pageHeader(
                "Domains",
                "authentik instances this device is joined to, which manage logins to it. Joining or leaving one asks for an administrator.",
            )}
            <section class="section">
                <h2 class="section-title">Joined domains</h2>
                ${this._list(this.domains)}
            </section>
            <section class="section">
                <h2 class="section-title">Join a domain</h2>
                <p class="intro">
                    Your authentik administrator can give you an enrollment token for this device.
                </p>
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
                    <button type="submit" ?disabled=${this.busy}>
                        ${this.busy ? "Waiting for an administrator…" : "Join"}
                    </button>
                </form>
            </section>
        `;
    }
}
