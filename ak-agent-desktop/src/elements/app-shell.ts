import "./header.js";
import "../pages/authorizations.js";
import "../pages/diagnostics.js";
import "../pages/domains.js";
import "../pages/mcp-instructions.js";
import "../pages/profile-status.js";
import "../pages/settings.js";
import "../pages/ssh-agent.js";
import "./ssh-status-badge.js";
import "./status-bar.js";
import {
    activeProfile,
    getSettings,
    getSshStatus,
    getVersions,
    listProfiles,
    profile,
    SshStatusResponse,
    takePendingPage,
    userInfo,
    Versions,
} from "../bridge";

import { SessionUser } from "@goauthentik/api";

import aiAgentIcon from "@carbon/icons/svg/32/ai-agent.svg?raw";
import debugIcon from "@carbon/icons/svg/32/debug.svg?raw";
import enterpriseIcon from "@carbon/icons/svg/32/enterprise.svg?raw";
import keyIcon from "@carbon/icons/svg/32/password.svg?raw";
import securityIcon from "@carbon/icons/svg/32/security.svg?raw";
import settingsIcon from "@carbon/icons/svg/32/settings.svg?raw";
import userIcon from "@carbon/icons/svg/32/user--avatar.svg?raw";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { css, html, LitElement, nothing } from "lit";
import { customElement, state } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

const PAGES = [
    ["authorizations", "Authorizations", securityIcon],
    ["profiles", "Profiles", userIcon],
    ["ssh", "SSH Agent", keyIcon],
    ["mcp", "MCP", aiAgentIcon],
    ["domains", "Domain", enterpriseIcon],
    ["settings", "Settings", settingsIcon],
] as const;

/** Only listed while the debug setting is on. */
const DIAGNOSTICS = ["diagnostics", "Diagnostics", debugIcon] as const;

type Page = (typeof PAGES)[number][0] | (typeof DIAGNOSTICS)[0];

@customElement("ak-app-shell")
export class AppShell extends LitElement {
    static styles = css`
        :host {
            display: flex;
            flex-direction: column;
            height: 100vh;
            overflow: hidden;
            background: var(--ak-global--color--surface--muted);
        }
        .dev-banner,
        .reauth-banner {
            box-sizing: border-box;
            display: flex;
            align-items: center;
            gap: var(--ak-global--spacer--sm);
            min-height: 2.5rem;
            padding: 0 var(--ak-global--spacer--md);
            font-size: var(--ak-global--font-size--xs);
            border-bottom: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
        }
        .dev-banner {
            background: color-mix(
                in oklch,
                var(--ak-global--color--warning--deep) 15%,
                transparent
            );
            color: var(--ak-global--color--warning--deep);
        }
        .reauth-banner {
            justify-content: space-between;
            background: color-mix(in oklch, var(--ak-global--color--danger) 15%, transparent);
            color: var(--ak-global--color--danger);
        }
        .body {
            flex: 1;
            display: flex;
            min-height: 0;
        }
        nav {
            width: 14.5rem;
            flex-shrink: 0;
            padding: var(--ak-global--spacer--md) var(--ak-global--spacer--sm);
            display: flex;
            flex-direction: column;
            gap: var(--ak-global--spacer--xs);
            background: var(--ak-global--color--surface);
            border-right: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
        }
        nav button {
            display: flex;
            align-items: center;
            gap: var(--ak-global--spacer--sm);
            height: 2.5rem;
            padding: 0 var(--ak-global--spacer--sm);
            border: none;
            border-radius: var(--ak-global--radius--sm);
            font: inherit;
            font-size: var(--ak-global--font-size--sm);
            text-align: left;
            cursor: pointer;
            background: transparent;
            color: var(--ak-global--color--ink--muted);
        }
        nav button svg {
            width: var(--ak-global--icon--font-size--md);
            height: var(--ak-global--icon--font-size--md);
            flex-shrink: 0;
            fill: currentColor;
        }
        nav button .label {
            flex: 1;
        }
        nav button:hover {
            background: var(--ak-global--color--surface--muted);
            color: var(--ak-global--color--ink);
        }
        nav button[aria-current="page"] {
            background: var(--ak-global--color--surface--muted);
            color: var(--ak-global--color--ink);
            font-weight: var(--ak-global--font-weight--semi-bold);
        }
        nav button[aria-current="page"] svg {
            color: var(--ak-global--color--active);
        }
        .content {
            flex: 1;
            overflow-y: auto;
        }
    `;

    @state()
    private page: Page = "authorizations";

    @state()
    private user?: SessionUser;

    @state()
    private profiles?: profile[];

    @state()
    private activeProfile?: string;

    @state()
    private versions?: Versions;

    @state()
    private sshStatus?: SshStatusResponse;

    @state()
    private debug = false;

    private _unlisten?: () => void;
    private _unlistenNavigate?: () => void;

    // The page comes from a deep link, so only accept known ones.
    private _navigate = async () => {
        const page = await takePendingPage();
        const known = PAGES.find(([p]) => p === page);

        if (known) {
            this.page = known[0];
        }
    };

    // ~/.ssh/config is usually edited elsewhere, so re-check when the window regains focus.
    private _refreshSshStatus = async () => {
        try {
            this.sshStatus = await getSshStatus();
        } catch (exc) {
            console.warn("Failed to fetch SSH status", exc);
        }
    };

    async connectedCallback(): Promise<void> {
        super.connectedCallback();
        window.addEventListener("focus", this._refreshSshStatus);
        this._unlisten = await listen("ak-config-reloaded", () => this._refresh());
        this._unlistenNavigate = await listen("ak-navigate", this._navigate);
        await this._navigate();
        await this._refresh();
    }

    firstUpdated(): void {
        // The window is created hidden to avoid flashing an empty webview.
        const win = getCurrentWindow();
        win.show().then(() => win.setFocus());
    }

    disconnectedCallback(): void {
        super.disconnectedCallback();
        window.removeEventListener("focus", this._refreshSshStatus);
        this._unlisten?.();
        this._unlistenNavigate?.();
    }

    private async _refresh(): Promise<void> {
        this.profiles = await listProfiles();
        this.activeProfile = await activeProfile();

        this.user = undefined;

        if (this.profiles.some((p) => p.name === this.activeProfile)) {
            try {
                this.user = await userInfo(this.activeProfile);
            } catch (exc) {
                console.warn("Failed to fetch user info", exc);
            }
        }

        await this._refreshSshStatus();
        await this._refreshDebug();

        try {
            this.versions = await getVersions();
        } catch (exc) {
            console.warn("Failed to fetch versions", exc);
        }
    }

    private _refreshDebug = async () => {
        try {
            this.debug = (await getSettings()).effective.debug ?? false;
        } catch (exc) {
            console.warn("Failed to fetch settings", exc);
        }

        if (!this.debug && this.page === "diagnostics") this.page = "settings";
    };

    renderPage() {
        switch (this.page) {
            case "profiles":
                return html`<ak-profile-status
                    .profiles=${this.profiles ?? []}
                    .activeProfile=${this.activeProfile}
                ></ak-profile-status>`;
            case "ssh":
                return html`<ak-ssh-agent .sshStatus=${this.sshStatus}></ak-ssh-agent>`;
            case "mcp":
                return html`<ak-mcp-instructions></ak-mcp-instructions>`;
            case "domains":
                return html`<ak-domains></ak-domains>`;
            case "settings":
                return html`<ak-settings></ak-settings>`;
            case "diagnostics":
                return html`<ak-diagnostics></ak-diagnostics>`;
            case "authorizations":
                return html`<ak-authorizations
                    .profile=${this.profiles?.find((p) => p.name === this.activeProfile)}
                    .showProfile=${(this.profiles?.length ?? 0) > 1}
                ></ak-authorizations>`;
        }
    }

    render() {
        return html`
            <ak-platform-header
                .profile=${this.profiles?.find((p) => p.name === this.activeProfile)}
                .user=${this.user}
                @mousedown=${(ev: MouseEvent) => {
                    const appWindow = getCurrentWindow();

                    if (ev.buttons === 1) {
                        // Primary (left) button
                        if (ev.detail === 2) {
                            appWindow.toggleMaximize(); // Maximize on double click
                        } else {
                            appWindow.startDragging(); // Else start dragging
                        }
                    }
                }}
            ></ak-platform-header>
            ${
                import.meta.env.DEV
                    ? html`<div class="dev-banner" role="status">
                          Development build: some features might not work.
                      </div>`
                    : nothing
            }
            ${this.profiles
                ?.filter((p) => p.status === "REAUTH_REQUIRED")
                .map(
                    (p) =>
                        html`<div
                            class="reauth-banner"
                            role="alert"
                            @ak-profile-added=${() => this._refresh()}
                        >
                            Your session for profile "${p.name}" has expired.
                            <ak-profile-setup reauth=${p.name}></ak-profile-setup>
                        </div>`,
                )}
            <div
                class="body"
                @ak-profile-added=${() => this._refresh()}
                @ak-profile-deleted=${() => this._refresh()}
                @ak-profile-switched=${() => this._refresh()}
                @ak-settings-changed=${this._refreshDebug}
            >
                <nav>
                    ${[...PAGES, ...(this.debug ? [DIAGNOSTICS] : [])].map(
                        ([page, label, pageIcon]) => html`
                            <button
                                aria-current=${this.page === page ? "page" : "false"}
                                @click=${() => (this.page = page)}
                            >
                                ${unsafeHTML(pageIcon)}
                                <span class="label">${label}</span>
                                ${
                                    page === "ssh"
                                        ? html`<ak-ssh-status-badge
                                              .status=${this.sshStatus?.status}
                                          ></ak-ssh-status-badge>`
                                        : nothing
                                }
                            </button>
                        `,
                    )}
                    <ak-status-bar .versions=${this.versions}></ak-status-bar>
                </nav>
                <div class="content">${this.renderPage()}</div>
            </div>
        `;
    }
}
