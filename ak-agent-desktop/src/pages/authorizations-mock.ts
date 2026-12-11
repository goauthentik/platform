/** Made-up authorizations for development builds, covering each state the list can show. */
import type { AuthRecord, Caller, CallerProcess } from "../bridge.js";

const now = Date.now();

function proc(pid: number, name: string, cmdline: string, signed: boolean | null): CallerProcess {
    return {
        pid,
        name,
        exe: cmdline.split(" ")[0],
        cmdline,
        signature:
            signed === null
                ? null
                : {
                      valid: signed,
                      identifier: `com.example.${name}`,
                      teamId: "EXAMPLE123",
                      signer: `Developer ID Application: ${name}`,
                  },
        userId: "501",
        user: "jdoe",
    };
}

function caller(chain: CallerProcess[], extra: Partial<Caller> = {}): Caller {
    const app = chain[chain.length - 1];

    return {
        chain,
        app: {
            pid: app.pid,
            name: app.name,
            path: app.exe ?? "",
            bundleId: `com.example.${app.name}`,
            icon: null,
        },
        unverified: null,
        detached: false,
        aiAgent: null,
        ...extra,
    };
}

function record(minutesAgo: number, r: Partial<AuthRecord>): AuthRecord {
    return {
        time: new Date(now - minutesAgo * 60_000),
        action: "Token exchange",
        target: "grafana",
        pid: r.caller?.chain[0]?.pid ?? 4242,
        outcome: "allowed",
        cached: false,
        details: [],
        profile: "default",
        ...r,
    };
}

export function mockAuthorizations(): AuthRecord[] {
    const terminal = proc(10273, "iTerm2", "/Applications/iTerm.app/Contents/MacOS/iTerm2", true);
    const kubectl = proc(10403, "kubectl", "kubectl get pods -n monitoring", true);
    const claude = proc(24099, "claude", "/usr/local/bin/claude --resume", true);
    const ssh = proc(24120, "ssh", "ssh deploy@build-01.internal", true);

    return [
        record(1, {
            caller: caller([kubectl, terminal]),
            target: "k8s-cluster-home",
            cached: true,
        }),
        record(2, { caller: caller([kubectl, terminal]), target: "k8s-cluster-home" }),
        record(9, {
            action: "SSH",
            target: "build-01.internal",
            profile: "staging",
            caller: caller([ssh, claude, terminal], {
                aiAgent: {
                    name: "Claude Code",
                    pid: 24099,
                    session: "6f1c2b9e",
                    evidence: "env",
                    vendorSigned: true,
                },
            }),
        }),
        record(15, {
            outcome: "denied",
            cached: true,
            profile: "staging",
            caller: caller([
                proc(
                    65200,
                    "Code Helper",
                    "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper",
                    true,
                ),
            ]),
            target: "k8s-cluster-home",
        }),
        record(31, {
            action: "Authorize",
            target: "sudo on web-03",
            profile: "work",
            caller: caller([proc(30110, "ak-sysd", "/usr/libexec/ak-sysd", true)]),
            details: [
                { label: "Host", value: "web-03.example.com" },
                { label: "Host user", value: "jdoe" },
                { label: "Host command", value: "systemctl restart nginx" },
            ],
        }),
        record(47, {
            outcome: "denied",
            action: "Current token",
            target: "authentik",
            caller: caller(
                [
                    proc(
                        51002,
                        "curl",
                        "curl -H @- https://id.example.com/api/v3/core/users/me/",
                        null,
                    ),
                ],
                {
                    unverified: "the process's executable changed after it started",
                },
            ),
        }),
        record(63, {
            outcome: "failed",
            action: "Who am I",
            target: "authentik",
            profile: "work",
            caller: caller([proc(52010, "python3", "python3 sync.py", false)], { detached: true }),
        }),
        record(120, { profile: null, caller: null }),
    ];
}
