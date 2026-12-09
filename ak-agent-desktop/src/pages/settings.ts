import { getPromptSettings, PromptSettings, setCustomPrompt, testPrompt } from "../bridge.js";

import { platform } from "@tauri-apps/plugin-os";

import { css, html, LitElement, nothing } from "lit";
import { customElement, state } from "lit/decorators.js";

/** The prompt each platform uses when there's no choice. */
const SYSTEM_PROMPTS: Record<string, string> = {
    windows: "Windows Hello",
    linux: "your desktop's polkit agent",
};

@customElement("ak-settings")
export class Settings extends LitElement {
    static styles = css`
        :host {
            display: block;
        }
        .section {
            background: var(--ak-global--color--surface);
            padding: var(--ak-global--spacer--lg);
            border-bottom: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            font-size: var(--ak-global--font-size--sm);
            color: var(--ak-global--color--ink);
        }
        .section-title {
            font-family: var(--ak-global--font-family--heading);
            font-size: var(--ak-global--font-size--sm);
            font-weight: var(--ak-global--font-weight--semi-bold);
            text-transform: uppercase;
            letter-spacing: 0.05em;
            margin: 0 0 var(--ak-global--spacer--md);
        }
        .intro {
            font-size: var(--ak-global--font-size--xs);
            color: var(--ak-global--color--ink--muted);
            margin: 0 0 var(--ak-global--spacer--md);
        }
        label {
            display: flex;
            align-items: flex-start;
            gap: var(--ak-global--spacer--sm);
            margin-bottom: var(--ak-global--spacer--md);
            cursor: pointer;
        }
        label input {
            margin: 0.2em 0 0;
        }
        .option {
            font-weight: var(--ak-global--font-weight--semi-bold);
        }
        .option .intro {
            margin: 0;
            font-weight: var(--ak-global--font-weight--normal);
        }
        .actions {
            display: flex;
            align-items: center;
            gap: var(--ak-global--spacer--sm);
            font-size: var(--ak-global--font-size--xs);
            color: var(--ak-global--color--ink--muted);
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
        button:disabled {
            opacity: 0.6;
            cursor: default;
        }
    `;

    @state()
    private prompt?: PromptSettings;

    /** Result of the last test prompt. */
    @state()
    private testResult?: string;

    @state()
    private testing = false;

    async connectedCallback(): Promise<void> {
        super.connectedCallback();

        if (platform() === "macos") this.prompt = await getPromptSettings();
    }

    private async _setCustomPrompt(enabled: boolean) {
        await setCustomPrompt(enabled);
        this.prompt = await getPromptSettings();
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

    private _option(custom: boolean, title: string, description: string) {
        const p = this.prompt;

        return html`<label>
            <input
                type="radio"
                name="prompt"
                .checked=${p?.customPrompt === custom}
                ?disabled=${p?.locked}
                @change=${() => this._setCustomPrompt(custom)}
            />
            <div class="option">
                ${title}
                <p class="intro">${description}</p>
            </div>
        </label>`;
    }

    private _promptSection() {
        const os = platform();

        if (os !== "macos") {
            return html`<div class="section">
                <h2 class="section-title">Authorization prompt</h2>
                <p class="intro">
                    Requests to use your account are confirmed with
                    ${SYSTEM_PROMPTS[os] ?? "the system's prompt"}.
                </p>
            </div>`;
        }

        return html`<div class="section">
            <h2 class="section-title">Authorization prompt</h2>
            <p class="intro">
                How you confirm requests by other apps to use your account.
                ${this.prompt?.locked ? "This setting is managed by your administrator." : nothing}
            </p>
            ${this._option(false, "System dialog", "The standard macOS Touch ID or password dialog.")}
            ${this._option(
                true,
                "authentik prompt (preview)",
                "Shows the requesting app, its code signature, the command you ran and the " +
                    "processes in between, with Touch ID built in.",
            )}
            <div class="actions">
                <button @click=${this._test} ?disabled=${this.testing}>Show test prompt</button>
                ${this.testResult ?? nothing}
            </div>
        </div>`;
    }

    render() {
        return this._promptSection();
    }
}
