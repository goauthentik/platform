import { SessionUser, SessionUserFromJSON } from "@goauthentik/api";

import { invoke } from "@tauri-apps/api/core";

export type ProfileStatus = "UNSPECIFIED" | "ACTIVE" | "FAILED" | "REAUTH_REQUIRED";

export interface profile {
    name: string;
    username: string;
    authentikUrl: string;
    lastRenewed?: Date;
    nextRenew?: Date;
    status?: ProfileStatus;
    dpopBound?: boolean;
    /** Cached from the last user info lookup. */
    avatar?: string;
}

export async function userInfo(profile: string): Promise<SessionUser> {
    const rawUser = await invoke<unknown>("get_user_info", { profile });

    return SessionUserFromJSON(rawUser);
}

export async function activeProfile(): Promise<string> {
    return await invoke<string>("active_profile");
}

export async function listProfiles(): Promise<profile[]> {
    interface r_profile {
        name: string;
        username: string;
        authentikUrl: string;
        lastRenewed?: string;
        nextRenew?: string;
        status?: ProfileStatus;
        dpopBound?: boolean;
        avatar?: string;
    }

    return await invoke<r_profile[]>("list_profiles").then((p) => {
        return p
            .map((prof) => {
                return {
                    ...prof,
                    lastRenewed: prof.lastRenewed ? new Date(prof.lastRenewed) : undefined,
                    nextRenew: prof.nextRenew ? new Date(prof.nextRenew) : undefined,
                } as profile;
            })
            .sort((a, b) => a.name.localeCompare(b.name));
    });
}

export interface ComponentVersion {
    version?: string;
    serverVersion?: string;
    error?: string;
}

export interface StableVersion {
    version: string;
    changelogUrl: string;
}

export interface Versions {
    agent: string;
    sysd: ComponentVersion;
    /** Set only when a newer release is available. */
    update?: StableVersion;
}

export async function getVersions(): Promise<Versions> {
    return await invoke<Versions>("get_versions");
}

export interface SshConfig {
    socketPath: string;
    /** Sockets pinned to a single profile, by profile name. */
    profileSocketPaths: Record<string, string>;
    systemSocketPath?: string;
    /** Hosts always sent to the fallback agent unless turned off in the settings. */
    builtinPassthroughHosts: string[];
}

export async function getSshConfig(): Promise<SshConfig> {
    return await invoke<SshConfig>("get_ssh_config");
}

export type SshStatus = "active" | "partial" | "unconfigured" | "notRunning";

export interface SshStatusResponse {
    status: SshStatus;
    /** Agent `ssh` uses for hosts without a specific config. */
    identityAgent?: string;
}

export async function getSshStatus(): Promise<SshStatusResponse> {
    return await invoke<SshStatusResponse>("get_ssh_status");
}

export interface SetupProfileOptions {
    name: string;
    authentikUrl: string;
    clientId: string;
    appSlug: string;
}

export async function setupProfile(opts: SetupProfileOptions): Promise<void> {
    return await invoke("setup_profile", { ...opts });
}

/** Sign in again with an existing profile's settings. */
export async function switchProfile(name: string): Promise<void> {
    return await invoke("switch_profile", { name });
}

export async function reauthProfile(name: string): Promise<void> {
    return await invoke("reauth_profile", { name });
}

export async function deleteProfile(name: string): Promise<void> {
    return await invoke("delete_profile", { name });
}

export type AuthOutcome = "allowed" | "denied" | "failed";

export interface CodeSignature {
    /** The signature checks out (macOS: the running code; Windows: the file). */
    valid: boolean;
    /** macOS signing identifier, e.g. `com.microsoft.VSCode`. */
    identifier: string | null;
    /** macOS team identifier. */
    teamId: string | null;
    /** Subject of the leaf signing certificate. */
    signer: string | null;
}

export interface CallerProcess {
    pid: number;
    name: string;
    exe: string | null;
    cmdline: string;
    signature: CodeSignature | null;
    /** uid on unix, SID on Windows. */
    userId: string | null;
    user: string | null;
}

export interface CallerApp {
    pid: number;
    name: string;
    /** The `.app` bundle on macOS, the executable elsewhere. */
    path: string;
    bundleId: string | null;
    /** Data URL. */
    icon: string | null;
}

export interface Caller {
    /** The requesting process first, then each parent up to the app. */
    chain: CallerProcess[];
    app: CallerApp | null;
    /** Why the chain can't be relied on. */
    unverified: string | null;
    /** The chain's real parent exited before the request. */
    detached: boolean;
    /** The AI coding agent the request runs under. */
    aiAgent: AiAgent | null;
}

export interface AiAgent {
    /** e.g. `Claude Code`. */
    name: string;
    /** The agent's process in the chain, when it was found there. */
    pid: number | null;
    /** The agent's conversation, when it names it. */
    session: string | null;
    /** What gave it away, strongest first. */
    evidence: "env" | "processPath" | "processArgv" | "processName";
    /** Whether its process carries its vendor's signature; null when there's nothing to check. */
    vendorSigned: boolean | null;
}

export interface AuthRecord {
    time: Date;
    action: string;
    /** Application, service or host access was requested for. */
    target: string;
    pid: number;
    cmdline?: string;
    parentCmdline?: string;
    /** Process chain up to the calling app. */
    caller?: Caller | null;
    outcome: AuthOutcome;
    /** Answered from an earlier prompt's result. */
    cached: boolean;
    /** What the requester said about the request, e.g. the host and command of a remote sudo. */
    details: { label: string; value: string }[];
    /** Agent profile the request was for, if known. */
    profile: string | null;
}

/** Newest first. */
export async function recentAuthorizations(): Promise<AuthRecord[]> {
    const records =
        await invoke<(Omit<AuthRecord, "time"> & { time: number })[]>("recent_authorizations");

    return records.map((r) => ({ ...r, time: new Date(r.time) }));
}

export interface Remember {
    /** Seconds an allowed request isn't prompted for again. */
    allow?: number;
    /** Seconds a denied request is denied again without prompting. */
    deny?: number;
}

export type RememberOperation =
    | "whoami"
    | "current_token"
    | "token_exchange"
    | "ssh_login"
    | "authorize";

/** The agent's config file settings, see `ak-agent/settings.schema.json`. Unset means default. */
export interface Settings {
    debug?: boolean;
    ssh_fallback_agent?: { socket_path: string; extra_passthrough_hosts?: string[] };
    profile_management?: {
        allowed_urls?: string[];
        allow_delete?: boolean;
        allow_plaintext_tokens?: boolean;
        require_dpop?: boolean;
    };
    authorization?: {
        remember?: Partial<Record<RememberOperation, Remember>>;
        allowed_exchange_audiences?: string[];
    };
    ssh?: { enabled?: boolean; agent_tunnel?: boolean; builtin_passthrough_hosts?: boolean };
    telemetry?: { update_check?: boolean; error_reporting?: boolean };
    experimental?: { custom_prompt?: boolean };
}

export interface SettingsResponse {
    /** What the user set. */
    user: Settings;
    /** Set by the administrator's policy, can't be changed. */
    policy: Settings;
    /** `user` with `policy` applied. */
    effective: Settings;
}

export async function getSettings(): Promise<SettingsResponse> {
    return await invoke<SettingsResponse>("get_settings");
}

/** Replaces the user's settings. */
export async function setSettings(settings: Settings): Promise<void> {
    return await invoke("set_settings", { settings });
}

/** Shows the authorization prompt as configured, without granting anything. True if approved. */
export async function testPrompt(): Promise<boolean> {
    return await invoke<boolean>("test_prompt");
}

/** Page requested by a deep link, if any. Cleared once taken. */
export async function takePendingPage(): Promise<string | null> {
    return await invoke<string | null>("take_pending_page");
}

export interface Domain {
    name: string;
    url: string;
    /** Set up by MDM or config management; can't be left from here. */
    managed: boolean;
    healthy?: boolean;
    active: boolean;
}

export async function listDomains(): Promise<Domain[]> {
    return await invoke<Domain[]>("list_domains");
}

/** Shows the OS's administrator dialog unless the app already runs as one. */
export async function joinDomain(name: string, authentikUrl: string, token: string): Promise<void> {
    await invoke("join_domain", { name, authentikUrl, token });
}

/** Shows the OS's administrator dialog unless the app already runs as one. */
export async function leaveDomain(name: string): Promise<void> {
    await invoke("leave_domain", { name });
}

export type CheckStatus = "ok" | "warning" | "error";

export interface Check {
    status: CheckStatus;
    title: string;
    detail: string;
    /** A fix the page offers, see `runCheckAction`. */
    action?: "reregister";
}

export interface DiagnosticsDomain extends Domain {
    /** Seconds this device's clock is ahead of the domain's authentik. */
    clockSkewSecs?: number;
    reachError?: string;
}

export interface PsoExtension {
    identifier: string;
    version: string;
    path: string;
    enabled?: boolean;
}

export interface PlatformSso {
    device?: Record<string, unknown>;
    login?: Record<string, unknown>;
    user?: Record<string, unknown>;
    tokens?: { received?: string; expiration?: string; expired: boolean };
}

export interface Esso {
    extensionIdentifier: string;
    teamIdentifier: string;
    type: string;
    urls: string[];
    /** `authsrv:` entries of the associated domains profile. */
    associatedDomains: string[];
    /** authentik URL MDM configured for this device. */
    managedUrl?: string;
}

export interface LinuxModule {
    /** Unset when it's in none of `searched`. */
    path?: string;
    searched: string[];
}

export interface Linux {
    nssModule: LinuxModule;
    pamModule: LinuxModule;
    /** Sources of the databases authentik serves, from `/etc/nsswitch.conf`. */
    nsswitch: Record<string, string>;
    /** `/etc/pam.d` files using `pam_authentik.so`, with the management groups that do. */
    pamServices: { service: string; types: string[] }[];
    directory?: { users: number; groups: number; currentUserListed: boolean };
    sysdUnit?: string;
    currentUser?: string;
    errors: string[];
}

export interface Windows {
    /** Unset when it isn't registered. */
    credentialProvider?: {
        disabled: boolean;
        excludedByPolicy: boolean;
        dll?: string;
        missing: string[];
    };
    /** What the credential provider cached from sysd. */
    cachedCapabilities?: { interactiveAuthAvailable: boolean; debug: boolean };
    webview2?: string;
    nativeHosts: { browser: string; manifest?: string; exists: boolean }[];
}

/** A profile's DPoP key. Only public details: the thumbprint identifies the key tokens are bound to. */
export interface DpopKey {
    profile: string;
    backend: "none" | "software" | "hardware";
    /** Where the private key is kept, e.g. "Secure Enclave". */
    storage?: string;
    /** Whether hardware (Secure Enclave, TPM) protects the private key. */
    hardwareProtected: boolean;
    thumbprint?: string;
    error?: string;
}

export interface Diagnostics {
    checks: Check[];
    app: { version: string; debugBuild: boolean; os: string; executable?: string };
    sysd: ComponentVersion & { capabilities: string[] };
    domains: DiagnosticsDomain[];
    domainsError?: string;
    profiles: Omit<profile, "lastRenewed" | "nextRenew" | "avatar">[];
    dpop: DpopKey[];
    paths: { label: string; path: string; exists: boolean }[];
    /** Only on macOS. */
    macos?: {
        mdm: Record<string, string>;
        extensions: PsoExtension[];
        platformSso: PlatformSso;
        esso?: Esso;
        errors: string[];
    };
    /** Only on Linux. */
    linux?: Linux;
    /** Only on Windows. */
    windows?: Windows;
}

/** Key material and the device token are left out, so the result can be shared. */
export async function diagnostics(): Promise<Diagnostics> {
    return await invoke<Diagnostics>("diagnostics");
}

/** The last 15 minutes of authentik's log lines, plus the OS's related ones with `system`. */
export async function diagnosticLogs(system: boolean): Promise<string> {
    return await invoke<string>("diagnostic_logs", { system });
}

/**
 * macOS only: registers the app with LaunchServices again, so a late associated domains profile
 * applies.
 */
export async function reregisterApp(): Promise<void> {
    await invoke("reregister_app");
}
