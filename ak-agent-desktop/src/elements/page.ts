import chevronIcon from "@carbon/icons/svg/32/chevron--right.svg?raw";

import { css, html, nothing, TemplateResult } from "lit";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

/** Layout shared by every page: a large header followed by cards. */
export const pageStyles = css`
    :host {
        display: flex;
        flex-direction: column;
        gap: var(--ak-global--spacer--lg);
        padding: var(--ak-global--spacer--xl) var(--ak-global--spacer--2xl);
        font-size: var(--ak-global--font-size--sm);
        color: var(--ak-global--color--ink);
    }
    .page-header {
        display: flex;
        align-items: flex-end;
        justify-content: space-between;
        gap: var(--ak-global--spacer--lg);
    }
    .page-header h1 {
        margin: 0;
        font-family: var(--ak-global--font-family--heading);
        font-size: var(--ak-global--font-size--2xl);
        font-weight: var(--ak-global--font-weight--bold);
        line-height: 1.2;
    }
    .page-header p {
        margin: var(--ak-global--spacer--xs) 0 0;
        color: var(--ak-global--color--ink--muted);
    }
    .page-header .actions {
        display: flex;
        align-items: center;
        gap: var(--ak-global--spacer--sm);
        flex-shrink: 0;
    }
    .grid {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(22rem, 1fr));
        gap: var(--ak-global--spacer--lg);
        align-items: start;
    }
    .section {
        background: var(--ak-global--color--surface);
        border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
        border-radius: var(--ak-global--radius--sm);
        padding: var(--ak-global--spacer--md) var(--ak-global--spacer--lg);
    }
    .section-title {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: var(--ak-global--spacer--sm);
        margin: 0 0 var(--ak-global--spacer--sm);
        font-family: var(--ak-global--font-family--heading);
        font-size: var(--ak-global--font-size--md);
        font-weight: var(--ak-global--font-weight--semi-bold);
    }
    .intro {
        font-size: var(--ak-global--font-size--xs);
        color: var(--ak-global--color--ink--muted);
        margin: 0 0 var(--ak-global--spacer--sm);
    }
    code {
        font-family: var(--ak-global--font-family--code);
    }
    button {
        font: inherit;
        font-size: var(--ak-global--font-size--xs);
        padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--sm);
        border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
        border-radius: var(--ak-global--radius--sm);
        background: var(--ak-global--color--surface);
        color: var(--ak-global--color--ink);
        cursor: pointer;
    }
    button:hover {
        background: var(--ak-global--color--surface--muted);
    }
    button:disabled {
        opacity: 0.6;
        cursor: default;
    }
    /* Connected toggle buttons, like PatternFly's toggle group, e.g. result filters or tabs. */
    .filters {
        display: flex;
        flex-wrap: wrap;
    }
    .filters button {
        position: relative;
        padding: var(--ak-global--spacer--xs) var(--ak-global--spacer--md);
        border-radius: 0;
    }
    .filters button + button {
        margin-left: calc(-1 * var(--ak-global--border-width--sm));
    }
    .filters button:first-child {
        border-radius: var(--ak-global--radius--sm) 0 0 var(--ak-global--radius--sm);
    }
    .filters button:last-child {
        border-radius: 0 var(--ak-global--radius--sm) var(--ak-global--radius--sm) 0;
    }
    .filters button[aria-pressed="true"],
    .filters button[aria-selected="true"] {
        /* Above its neighbours, so its whole border shows. */
        z-index: 1;
        border-color: var(--ak-global--color--active);
        background: color-mix(in oklch, var(--ak-global--color--active) 14%, transparent);
    }
    /* Expand toggle inside a <summary>, turned down while its <details> is open. */
    .chevron {
        display: flex;
        color: var(--ak-global--color--ink--muted);
        transition: transform 0.15s;
    }
    .chevron svg {
        width: var(--ak-global--icon--font-size--md);
        height: var(--ak-global--icon--font-size--md);
        fill: currentColor;
    }
    details[open] > summary .chevron {
        transform: rotate(90deg);
    }
    /* Like PatternFly's empty state: icon, title, text and an optional action. */
    .empty-state {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: var(--ak-global--spacer--sm);
        padding: var(--ak-global--spacer--2xl) var(--ak-global--spacer--lg);
        text-align: center;
    }
    .empty-state svg {
        width: var(--ak-global--icon--font-size--xl);
        height: var(--ak-global--icon--font-size--xl);
        fill: var(--ak-global--color--ink--muted);
    }
    .empty-state h2 {
        margin: 0;
        font-family: var(--ak-global--font-family--heading);
        font-size: var(--ak-global--font-size--lg);
    }
    .empty-state p {
        max-width: 28rem;
        margin: 0;
        color: var(--ak-global--color--ink--muted);
    }
    .badge {
        background: color-mix(in oklch, var(--badge) 15%, transparent);
        color: var(--badge);
        font-size: var(--ak-global--font-size--xs);
        font-weight: var(--ak-global--font-weight--semi-bold);
        padding: 0 var(--ak-global--spacer--sm);
        border-radius: var(--ak-global--radius--pill);
        white-space: nowrap;
    }
    .badge.success {
        --badge: var(--ak-global--color--success);
    }
    .badge.warning {
        --badge: var(--ak-global--color--warning--deep);
    }
    .badge.danger {
        --badge: var(--ak-global--color--danger);
    }
    .badge.muted {
        --badge: var(--ak-global--color--ink--muted);
    }
    .badge.primary {
        --badge: var(--ak-global--color--primary);
    }
`;

export function pageHeader(
    title: string,
    description: unknown,
    actions?: TemplateResult | typeof nothing,
) {
    return html`<header class="page-header">
        <div>
            <h1>${title}</h1>
            <p>${description}</p>
        </div>
        ${actions ? html`<div class="actions">${actions}</div>` : nothing}
    </header>`;
}

export const chevron = html`<span class="chevron" aria-hidden="true"
    >${unsafeHTML(chevronIcon)}</span
>`;

/** `icon` is a raw SVG, e.g. a Carbon icon imported with `?raw`. */
export function emptyState(icon: string, title: string, text: string, action?: TemplateResult) {
    return html`<div class="empty-state">
        ${unsafeHTML(icon)}
        <h2>${title}</h2>
        <p>${text}</p>
        ${action ?? nothing}
    </div>`;
}
