import "../elements/profile-setup.js";
import { deleteProfile, type profile, switchProfile } from "../bridge.js";
import { emptyState, pageHeader, pageStyles } from "../elements/page.js";
import type { ProfileSetup } from "../elements/profile-setup.js";

import overflowIcon from "@carbon/icons/svg/32/overflow-menu--vertical.svg?raw";
import userIcon from "@carbon/icons/svg/32/user--avatar.svg?raw";
import { openUrl } from "@tauri-apps/plugin-opener";

import { css, html, LitElement, nothing } from "lit";
import { customElement, property, state } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

export function hostOf(url: string): string {
    try {
        return new URL(url).host;
    } catch {
        return url;
    }
}

export type RenewalStatus = "active" | "expiring" | "expired" | "disconnected";

export function renewalStatus(nextRenew: Date | string | null | undefined): RenewalStatus {
    if (!nextRenew) return "disconnected";
    const next = new Date(nextRenew);
    const now = Date.now();
    const diff = next.getTime() - now;

    if (diff < 0) return "expired";

    if (diff < 30 * 60 * 1000) return "expiring";

    return "active";
}

export const STATUS_LABELS: Record<RenewalStatus, string> = {
    active: "Valid",
    expiring: "Expiring soon",
    expired: "Needs renewal",
    disconnected: "Not connected",
};

function formatDate(d: Date | string | null | undefined): string {
    if (!d) return "—";

    return new Date(d).toLocaleTimeString(undefined, {
        year: "numeric",
        month: "short",
        day: "numeric",
    });
}

@customElement("ak-profile-status")
export class ProfileStatus extends LitElement {
    static styles = [
        pageStyles,
        css`
            .profile {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--md);
            }
            .avatar {
                width: 52px;
                height: 52px;
                border-radius: 50%;
                flex-shrink: 0;
                background: var(--ak-global--color--surface--muted);
            }
            .who {
                flex: 1;
                min-width: 0;
            }
            .who h2 {
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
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
            .profile-actions {
                position: relative;
                display: flex;
                align-items: center;
                gap: var(--ak-global--spacer--sm);
            }
            .menu-toggle {
                display: flex;
                padding: var(--ak-global--spacer--xs);
            }
            .menu-toggle svg {
                width: 16px;
                height: 16px;
                fill: currentColor;
            }
            .menu {
                position: absolute;
                top: calc(100% + var(--ak-global--spacer--xs));
                right: 0;
                z-index: 10;
                display: flex;
                flex-direction: column;
                min-width: 12rem;
                padding: var(--ak-global--spacer--xs) 0;
                border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
                border-radius: var(--ak-global--radius--sm);
                background: var(--ak-global--color--surface);
                box-shadow: 0 4px 12px var(--ak-global--color--scrim--light);
            }
            .menu button {
                border: none;
                border-radius: 0;
                padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
                text-align: start;
                white-space: nowrap;
            }
            .menu button.danger {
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
            .error {
                color: var(--ak-global--color--danger);
            }
        `,
    ];

    @property({ type: Array }) profiles: profile[] = [];
    @property() activeProfile?: string;

    /** Name of the profile whose delete button was clicked once and awaits confirmation. */
    @state() private confirmDelete?: string;

    @state() private actionError?: string;

    /** Name of the profile whose actions menu is open. */
    @state() private menuFor?: string;

    connectedCallback() {
        super.connectedCallback();
        document.addEventListener("click", this._onDocumentClick);
        document.addEventListener("keydown", this._onKeydown);
    }

    disconnectedCallback() {
        super.disconnectedCallback();
        document.removeEventListener("click", this._onDocumentClick);
        document.removeEventListener("keydown", this._onKeydown);
    }

    private _onDocumentClick = (ev: MouseEvent) => {
        if (!this.menuFor) return;

        const inside = ev
            .composedPath()
            .some((el) => el instanceof HTMLElement && el.classList.contains("profile-actions"));

        if (!inside) this._closeMenu();
    };

    private _onKeydown = (ev: KeyboardEvent) => {
        if (ev.key === "Escape") this._closeMenu();
    };

    private _closeMenu() {
        this.menuFor = undefined;
        this.confirmDelete = undefined;
    }

    private _toggleMenu(name: string) {
        if (this.menuFor === name) {
            this._closeMenu();

            return;
        }

        this.confirmDelete = undefined;
        this.menuFor = name;
    }

    private async _activate(name: string): Promise<void> {
        this.actionError = undefined;

        try {
            await switchProfile(name);
        } catch (exc) {
            console.warn("Failed to switch profile", exc);

            this.actionError = String(exc);

            return;
        }

        this.dispatchEvent(
            new CustomEvent("ak-profile-switched", { bubbles: true, composed: true }),
        );
    }

    private _reauth(name: string) {
        this._closeMenu();

        this.renderRoot
            .querySelector<ProfileSetup>(`ak-profile-setup[reauth="${CSS.escape(name)}"]`)
            ?.open();
    }

    private async _delete(name: string): Promise<void> {
        if (this.confirmDelete !== name) {
            this.confirmDelete = name;

            return;
        }

        this.confirmDelete = undefined;
        this.menuFor = undefined;
        this.actionError = undefined;

        try {
            await deleteProfile(name);
        } catch (exc) {
            console.warn("Failed to delete profile", exc);

            this.actionError = String(exc);

            return;
        }

        this.dispatchEvent(
            new CustomEvent("ak-profile-deleted", { bubbles: true, composed: true }),
        );
    }

    private _status(p: profile) {
        if (p.status === "REAUTH_REQUIRED")
            return html`<span class="badge danger">Session expired</span>`;

        if (p.status === "FAILED") return html`<span class="badge danger">Renewal failed</span>`;

        const status = renewalStatus(p.nextRenew);

        const cls = {
            active: "success",
            expiring: "warning",
            expired: "danger",
            disconnected: "muted",
        };

        return html`<span class="badge ${cls[status]}">${STATUS_LABELS[status]}</span>`;
    }

    private _profile(p: profile) {
        const active = p.name === this.activeProfile;

        return html`<section class="section" aria-label="Profile ${p.name}">
            <div class="profile">
                ${
                    p.avatar
                        ? html`<img class="avatar" src=${p.avatar} alt="" />`
                        : html`<span class="avatar"></span>`
                }
                <div class="who">
                    <h2>
                        ${p.name}
                        ${active ? html`<span class="badge primary">Active</span>` : nothing}
                    </h2>
                    <div class="meta">${p.username} · ${hostOf(p.authentikUrl)}</div>
                    <div class="badges">
                        ${this._status(p)}
                        ${
                            p.dpopBound
                                ? html`<span
                                      class="badge primary"
                                      title="Tokens are bound to a key on this device (DPoP)"
                                      >Key-bound</span
                                  >`
                                : nothing
                        }
                    </div>
                </div>
                <div class="profile-actions">
                    ${
                        active
                            ? nothing
                            : html`<button @click=${() => this._activate(p.name)}>Activate</button>`
                    }
                    <button
                        class="menu-toggle"
                        aria-label="Actions for ${p.name}"
                        aria-haspopup="menu"
                        aria-expanded=${this.menuFor === p.name ? "true" : "false"}
                        @click=${() => this._toggleMenu(p.name)}
                    >
                        ${unsafeHTML(overflowIcon)}
                    </button>
                    ${
                        this.menuFor === p.name
                            ? html`<div class="menu" role="menu">
                                  <button role="menuitem" @click=${() => this._reauth(p.name)}>
                                      Sign in again
                                  </button>
                                  <button
                                      role="menuitem"
                                      @click=${() => {
                                          this._closeMenu();
                                          openUrl(p.authentikUrl);
                                      }}
                                  >
                                      Open authentik
                                  </button>
                                  <button
                                      role="menuitem"
                                      class="danger"
                                      @click=${() => this._delete(p.name)}
                                  >
                                      ${
                                          this.confirmDelete === p.name
                                              ? "Click again to delete"
                                              : "Delete"
                                      }
                                  </button>
                              </div>`
                            : nothing
                    }
                    <ak-profile-setup reauth=${p.name} no-button></ak-profile-setup>
                </div>
            </div>
            <dl>
                <div>
                    <dt>Server</dt>
                    <dd>${p.authentikUrl}</dd>
                </div>
                <div>
                    <dt>Session key</dt>
                    <dd>${p.dpopBound ? "Bound to this device" : "Not bound"}</dd>
                </div>
                <div>
                    <dt>Last renewed</dt>
                    <dd>${formatDate(p.lastRenewed)}</dd>
                </div>
                <div>
                    <dt>Next renewal</dt>
                    <dd>${formatDate(p.nextRenew)}</dd>
                </div>
            </dl>
        </section>`;
    }

    render() {
        return html`
            ${pageHeader(
                "Profiles",
                "Each profile connects this device to one authentik account. Apps use the active profile.",
                html`<ak-profile-setup></ak-profile-setup>`,
            )}
            ${this.actionError ? html`<div class="error">${this.actionError}</div>` : nothing}
            ${
                this.profiles.length === 0
                    ? html`<div class="section">
                          ${emptyState(
                              userIcon,
                              "No profiles",
                              "Add a profile to connect this device to your authentik account.",
                              html`<ak-profile-setup></ak-profile-setup>`,
                          )}
                      </div>`
                    : this.profiles.map((p) => this._profile(p))
            }
        `;
    }
}
