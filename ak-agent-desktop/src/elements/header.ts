import type { profile } from "../bridge.js";
import { hostOf, renewalStatus, STATUS_LABELS } from "../pages/profile-status.js";

import { SessionUser } from "@goauthentik/api";
import logoSvg from "@goauthentik/brand-assets/icon_left_brand_white.svg?raw";

import { platform } from "@tauri-apps/plugin-os";

import { css, html, LitElement, nothing } from "lit";
import { customElement, property } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

@customElement("ak-platform-header")
export class Header extends LitElement {
    @property({ attribute: false })
    profile?: profile;

    @property({ attribute: false })
    user?: SessionUser;

    static styles = css`
        :host {
            display: block;
            background: var(--ak-global--color--accent);
        }
        .header {
            display: flex;
            justify-content: space-between;
            align-items: center;
            padding: 0 16px;
            height: 52px;
            cursor: default;
            user-select: none;
        }
        .logo {
            display: flex;
            align-items: center;
            justify-content: center;
        }
        .logo[data-platform="macos"] {
            padding-left: 4.5rem;
        }
        .logo svg {
            height: 26px;
            width: auto;
        }
        .user {
            display: flex;
            align-items: center;
            gap: var(--ak-global--spacer--sm);
            height: 32px;
            padding: 0 var(--ak-global--spacer--xs) 0 var(--ak-global--spacer--sm);
            border-radius: var(--ak-global--radius--sm);
            background: rgba(0, 0, 0, 0.18);
            color: var(--ak-global--color--ink--pin-dark);
            font-size: var(--ak-global--font-size--xs);
            white-space: nowrap;
        }
        .status {
            font-weight: 600;
            padding: 0 var(--ak-global--spacer--sm);
            border-radius: var(--ak-global--radius--pill);
            background: rgba(255, 255, 255, 0.2);
        }
        .status.bad {
            background: var(--ak-global--color--danger);
        }
        .avatar {
            width: 24px;
            height: 24px;
            border-radius: 50%;
            background: rgba(255, 255, 255, 0.2);
        }
    `;

    private _startDrag(e: MouseEvent) {
        if (e.button !== 0) return;
        const target = e.composedPath()[0] as HTMLElement;

        if (target.closest?.("button, a")) return;

        void import("@tauri-apps/api/window")
            .then(({ getCurrentWindow }) => void getCurrentWindow().startDragging())
            .catch(() => {
                /* not in Tauri */
            });
    }

    private _user() {
        const p = this.profile;

        if (!p) return nothing;

        const renewal = renewalStatus(p.nextRenew);
        const failed = p.status === "FAILED" || p.status === "REAUTH_REQUIRED";

        const status = [
            failed ? "Session expired" : STATUS_LABELS[renewal],
            p.dpopBound ? "Key-bound" : undefined,
        ]
            .filter(Boolean)
            .join(" · ");

        const avatar = this.user?.user.avatar || p.avatar;

        return html`<div class="user" title="Profile ${p.name}">
            <span>${p.username} · ${hostOf(p.authentikUrl)}</span>
            <span
                class="status ${failed || renewal === "expired" || renewal === "disconnected" ? "bad" : ""}"
                >${status}</span
            >
            ${avatar ? html`<img class="avatar" src=${avatar} alt="" />` : nothing}
        </div>`;
    }

    render() {
        return html`
            <div class="header" @mousedown=${this._startDrag}>
                <div class="logo" data-platform="${platform()}">${unsafeHTML(logoSvg)}</div>
                ${this._user()}
            </div>
        `;
    }
}
