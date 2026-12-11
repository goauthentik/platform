import checkmarkIcon from "@carbon/icons/svg/32/checkmark.svg?raw";
import copyIcon from "@carbon/icons/svg/32/copy.svg?raw";

import { css, html, LitElement } from "lit";
import { customElement, property, state } from "lit/decorators.js";
import { unsafeHTML } from "lit/directives/unsafe-html.js";

/** A code block with a copy button, like PatternFly's clipboard copy. */
@customElement("ak-code-copy")
export class CodeCopy extends LitElement {
    static styles = css`
        :host {
            display: flex;
            align-items: flex-start;
            margin: var(--ak-global--spacer--xs) 0 var(--ak-global--spacer--sm);
            border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            border-radius: var(--ak-global--radius--sm);
            background: var(--ak-global--color--surface--muted);
        }
        pre {
            flex: 1;
            min-width: 0;
            margin: 0;
            padding: var(--ak-global--spacer--sm) var(--ak-global--spacer--md);
            font-family: var(--ak-global--font-family--code);
            font-size: var(--ak-global--font-size--xs);
            overflow-x: auto;
            user-select: text;
        }
        code {
            /* Browsers give <code> their own monospace font, so it doesn't inherit the theme's. */
            font-family: var(--ak-global--font-family--code);
        }
        button {
            display: flex;
            padding: var(--ak-global--spacer--sm);
            border: none;
            border-left: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            background: transparent;
            color: var(--ak-global--color--ink--muted);
            cursor: pointer;
        }
        button:hover {
            color: var(--ak-global--color--ink);
        }
        button.copied {
            color: var(--ak-global--color--success);
        }
        svg {
            width: var(--ak-global--icon--font-size--md);
            height: var(--ak-global--icon--font-size--md);
            fill: currentColor;
        }
    `;

    @property()
    text = "";

    @state()
    private copied = false;

    private async _copy() {
        await navigator.clipboard.writeText(this.text);
        this.copied = true;
        setTimeout(() => (this.copied = false), 1500);
    }

    render() {
        return html`<pre><code>${this.text}</code></pre>
            <button
                class=${this.copied ? "copied" : ""}
                aria-label=${this.copied ? "Copied" : "Copy to clipboard"}
                title=${this.copied ? "Copied" : "Copy to clipboard"}
                @click=${this._copy}
            >
                ${unsafeHTML(this.copied ? checkmarkIcon : copyIcon)}
            </button>`;
    }
}
