import {
    getPromptSettings,
    getSshConfig,
    PromptSettings,
    setCustomPrompt,
    setSshFallbackAgent,
    SshConfig,
    testPrompt,
} from "../bridge.js";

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
        .choice {
            display: flex;
            align-items: flex-start;
            gap: var(--ak-global--spacer--sm);
            margin-bottom: var(--ak-global--spacer--md);
            cursor: pointer;
        }
        .choice input {
            margin: 0.2em 0 0;
        }
        label:not(.choice) {
            display: block;
            margin-bottom: var(--ak-global--spacer--md);
            font-size: var(--ak-global--font-size--xs);
            font-weight: var(--ak-global--font-weight--semi-bold);
        }
        .hint {
            display: block;
            font-weight: var(--ak-global--font-weight--normal);
            color: var(--ak-global--color--ink--muted);
        }
        label:not(.choice) input,
        textarea {
            display: block;
            width: 100%;
            box-sizing: border-box;
            margin-top: var(--ak-global--spacer--xs);
            padding: var(--ak-global--spacer--form-element) var(--ak-global--spacer--sm);
            font-family: var(--ak-global--font-family--code);
            font-weight: var(--ak-global--font-weight--normal);
            font-size: var(--ak-global--font-size--xs);
            border: var(--ak-global--border-width--sm) solid var(--ak-global--color--border);
            border-radius: var(--ak-global--radius--sm);
            background: var(--ak-global--color--surface--muted);
            color: var(--ak-global--color--ink);
        }
        textarea {
            resize: vertical;
        }
        code {
            font-family: var(--ak-global--font-family--code);
        }
        .error {
            color: var(--ak-global--color--danger);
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
        button[type="submit"] {
            border: none;
            background: var(--ak-global--color--primary);
            color: var(--ak-global--color--surface);
        }
        button[type="submit"]:hover {
            background: var(--ak-global--color--primary--active);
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

    @state()
    private ssh?: SshConfig;

    @state()
    private sshStatus?: { error: boolean; message: string };

    @state()
    private sshBusy = false;

    async connectedCallback(): Promise<void> {
        super.connectedCallback();

        if (platform() === "macos") this.prompt = await getPromptSettings();

        this.ssh = await getSshConfig();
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

        return html`<label class="choice">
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

    private async _saveSsh(ev: SubmitEvent) {
        ev.preventDefault();
        const data = new FormData(ev.target as HTMLFormElement);
        const socketPath = (data.get("socketPath") as string).trim();

        const hosts = (data.get("hosts") as string)
            .split("\n")
            .map((l) => l.trim())
            .filter(Boolean);

        this.sshBusy = true;

        try {
            await setSshFallbackAgent(socketPath, hosts);
            this.ssh = await getSshConfig();
            this.sshStatus = { error: false, message: "Saved." };
        } catch (exc) {
            this.sshStatus = { error: true, message: String(exc) };
        } finally {
            this.sshBusy = false;
        }
    }

    private _sshSection() {
        const c = this.ssh;

        if (!c) return nothing;

        const disabled = this.sshBusy || c.fallbackLocked;

        return html`<div class="section">
            <h2 class="section-title">SSH fallback agent</h2>
            <p class="intro">
                Hosts not managed by authentik (such as github.com or gitlab.com) can be forwarded
                to another SSH agent, for example your system agent or a hardware key agent. Leave
                the socket empty to disable forwarding.
                ${c.fallbackLocked ? "This setting is managed by your administrator." : nothing}
            </p>
            <form @submit=${this._saveSsh}>
                <label>
                    Fallback agent socket
                    <input
                        name="socketPath"
                        .value=${c.fallbackSocketPath}
                        placeholder=${c.systemSocketPath ?? ""}
                        ?disabled=${disabled}
                    />
                </label>
                <label>
                    Extra passthrough hosts
                    <span class="hint"
                        >One <code>known_hosts</code> line per host, e.g. the output of
                        <code>ssh-keyscan host.example.com</code>.${
                            c.builtinPassthroughHosts
                                ? " github.com and gitlab.com are always included."
                                : nothing
                        }</span
                    >
                    <textarea
                        name="hosts"
                        rows="4"
                        .value=${c.extraPassthroughHosts.join("\n")}
                        ?disabled=${disabled}
                    ></textarea>
                </label>
                <div class="actions">
                    <button type="submit" ?disabled=${disabled}>Save</button>
                    ${
                        this.sshStatus
                            ? html`<span class=${this.sshStatus.error ? "error" : ""}
                                  >${this.sshStatus.message}</span
                              >`
                            : nothing
                    }
                </div>
            </form>
        </div>`;
    }

    render() {
        return html`${this._promptSection()}${this._sshSection()}`;
    }
}
