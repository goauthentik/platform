//! Whether an AI coding agent is behind a request, after sshush (executable names),
//! aws-creds (environment variables, and how much each kind of evidence is worth) and the
//! agents' own sources, cross-checked with vercel's detect-agent, std-env, mise and
//! gitbutler.

use serde::{Deserialize, Serialize};

use crate::CallerProcess;

/// The AI coding agent a request runs under, e.g. Claude Code running `git push`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAgent {
    /// Display name, e.g. `Claude Code`.
    pub name: String,
    /// Pid of the agent's process in [`Caller::chain`](crate::Caller::chain), when it was
    /// found there.
    pub pid: Option<u32>,
    /// The agent's conversation, when it names it in the environment.
    pub session: Option<String>,
    pub evidence: AiAgentEvidence,
    /// Whether the agent's process carries its vendor's valid code signature; `false`
    /// for a binary posing as the agent. `None` when there's nothing to check: the
    /// process wasn't found, the agent ships no signed binary we know of, or the
    /// platform has no code signatures.
    pub vendor_signed: Option<bool>,
}

/// What gave the agent away, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiAgentEvidence {
    /// A variable the agent sets in the environment of the commands it runs.
    Env,
    /// The executable of a process in the chain, as the kernel reports it.
    ProcessPath,
    /// The arguments of a process: the script an interpreter runs, or `argv[0]`.
    ProcessArgv,
    /// A process's name, when its executable couldn't be read.
    ProcessName,
}

/// An AI coding agent: the environment variables it sets in the commands it runs
/// (`markers` say it's there, `sessions` also name its conversation) and the executable
/// names of its CLI. From sshush and aws-creds.
struct KnownAgent {
    name: &'static str,
    markers: &'static [&'static str],
    sessions: &'static [&'static str],
    executables: &'static [&'static str],
    /// Who signs the agent's own binary, for agents that ship one.
    signer: Option<KnownSigner>,
}

/// A vendor's code signing identity. It only confirms a match by name: vendors sign
/// their desktop apps the same way (Claude.app shares Claude Code's team), so it
/// can't find an agent on its own.
struct KnownSigner {
    /// macOS Developer ID team.
    team_id: Option<&'static str>,
    /// Windows Authenticode publisher, the signing certificate's display name.
    publisher: Option<&'static str>,
}

/// Specific markers come before shared ones: Kilo Code is an opencode fork and also sets
/// `OPENCODE`. Sources are the agents' own code or docs unless noted.
const AI_AGENTS: &[KnownAgent] = &[
    KnownAgent {
        name: "Claude Code",
        // code.claude.com/docs/en/env-vars; CLAUDE_CODE_ENTRYPOINT per aws-creds.
        markers: &[
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_ENTRYPOINT",
        ],
        sessions: &[
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_REMOTE_SESSION_ID",
            "CLAUDE_CODE_BRIDGE_SESSION_ID",
        ],
        executables: &["claude"],
        // `Developer ID Application: Anthropic PBC (Q6L2SF6YDW)`, read off the binary.
        // ponytail: no Windows publisher until one is confirmed; a wrong one flags
        // every Windows user.
        signer: Some(KnownSigner {
            team_id: Some("Q6L2SF6YDW"),
            publisher: None,
        }),
    },
    KnownAgent {
        name: "Codex",
        // codex-rs/core/src/spawn.rs, protocol/src/shell_environment.rs.
        markers: &[
            "CODEX_SANDBOX",
            "CODEX_SANDBOX_NETWORK_DISABLED",
            "CODEX_CI",
        ],
        sessions: &["CODEX_THREAD_ID", "CODEX_SESSION_ID"],
        executables: &["codex"],
        // `Developer ID Application: OpenAI OpCo, LLC (2DC432GLL2)`, read off the binary.
        signer: Some(KnownSigner {
            team_id: Some("2DC432GLL2"),
            publisher: None,
        }),
    },
    KnownAgent {
        name: "Gemini CLI",
        // packages/core/src/services/shellExecutionService.ts.
        markers: &["GEMINI_CLI", "GEMINI_CLI_IN_SHELL"],
        sessions: &[],
        executables: &["gemini"],
        signer: None,
    },
    KnownAgent {
        name: "Qwen Code",
        // packages/core/src/services/shellExecutionService.ts, shellContextEnv.ts.
        markers: &["QWEN_CODE"],
        sessions: &["QWEN_CODE_SESSION_ID"],
        executables: &["qwen"],
        signer: None,
    },
    KnownAgent {
        name: "Kilo Code",
        // KILO_PID per gitbutler's detector; Kilo otherwise looks like opencode.
        markers: &["KILO_PID"],
        sessions: &[],
        executables: &["kilo", "kilocode"],
        signer: None,
    },
    KnownAgent {
        name: "opencode",
        // packages/core/src/tool/plugin/shell.ts. Its releases are signed by team
        // 5NZ4Q7NXJ4, but Homebrew builds it from source, ad-hoc signed.
        markers: &["OPENCODE", "OPENCODE_TERMINAL"],
        sessions: &["OPENCODE_SESSION_ID"],
        executables: &["opencode"],
        signer: None,
    },
    KnownAgent {
        name: "Crush",
        // internal/shell/shell.go.
        markers: &["CRUSH"],
        sessions: &[],
        executables: &["crush"],
        signer: None,
    },
    KnownAgent {
        name: "Goose",
        // crates/goose/src/agents/platform_extensions/developer/shell.rs; the session
        // variable per aws-creds.
        markers: &["GOOSE_TERMINAL"],
        sessions: &["GOOSE_SESSION_ID"],
        executables: &["goose"],
        signer: None,
    },
    KnownAgent {
        name: "Amp",
        // Per aws-creds and a static inspection of the binary; no official docs.
        markers: &[],
        sessions: &["AMP_CURRENT_THREAD_ID", "AMP_THREAD_ID", "AMP_SESSION_ID"],
        executables: &["amp"],
        signer: None,
    },
    KnownAgent {
        name: "Cursor Agent",
        // Not CURSOR_TRACE_ID: Cursor sets it in the user's own terminals too.
        markers: &["CURSOR_AGENT"],
        sessions: &[],
        executables: &["cursor-agent"],
        signer: None,
    },
    KnownAgent {
        name: "GitHub Copilot CLI",
        // github/copilot-cli changelog 0.0.421.
        markers: &["COPILOT_CLI"],
        sessions: &[],
        executables: &["copilot"],
        signer: None,
    },
    KnownAgent {
        name: "Cline",
        // Set in the VS Code terminals Cline runs commands in.
        markers: &["CLINE_ACTIVE"],
        sessions: &[],
        executables: &[],
        signer: None,
    },
    KnownAgent {
        name: "Roo Code",
        markers: &["ROO_ACTIVE", "ROO_CLI_RUNTIME"],
        sessions: &[],
        executables: &[],
        signer: None,
    },
    KnownAgent {
        name: "Aider",
        // Sets nothing in the commands it runs.
        markers: &[],
        sessions: &[],
        executables: &["aider"],
        signer: None,
    },
];

/// The emerging cross-agent convention, `AI_AGENT=<agent>` (VS Code's Copilot, Crush,
/// opencode). Only used when no agent's own markers match.
const GENERIC_AGENT_VAR: &str = "AI_AGENT";

/// A display name for an `AI_AGENT` value.
fn generic_agent_name(value: &str) -> String {
    if value.starts_with("github_copilot") {
        return "GitHub Copilot".to_owned();
    }
    AI_AGENTS
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(value) || a.executables.contains(&value))
        .map_or_else(|| value.to_owned(), |a| a.name.to_owned())
}

/// Runtimes that run an agent's CLI as a script, e.g. `node /opt/homebrew/bin/gemini`.
fn is_interpreter(name: &str) -> bool {
    ["node", "bun", "deno"].contains(&name) || name.starts_with("python")
}

/// The agent whose CLI is called `name`: exactly, or with a `-<suffix>` (sshush), and
/// case-sensitively, so GUI apps with similar names ("Claude", "Claude Helper",
/// "Cursor") don't count. A terminal inside the Claude desktop app is the user's.
fn agent_named(name: &str) -> Option<&'static KnownAgent> {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    AI_AGENTS.iter().find(|a| {
        a.executables.iter().any(|cli| {
            name == *cli
                || name
                    .strip_prefix(cli)
                    .is_some_and(|rest| rest.starts_with('-') && !rest.contains(' '))
        })
    })
}

/// The agent `process` runs, by the strongest evidence there is (aws-creds): the
/// executable's path from the kernel, or for an interpreter the script it runs. argv
/// is weaker, a process can rewrite it (node does for `process.title`), and the name
/// weaker still: truncated, and only used without a path.
fn agent_of(process: &CallerProcess) -> Option<(&'static KnownAgent, AiAgentEvidence)> {
    let file_name = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
    let mut args = process.cmdline.split(' ');
    let argv0 = args.next().map(file_name);
    let Some(exe) = process.exe.as_deref() else {
        return agent_named(&process.name).map(|a| (a, AiAgentEvidence::ProcessName));
    };
    let exe = file_name(&exe.to_string_lossy());
    if !is_interpreter(&exe) {
        if let Some(agent) = agent_named(&exe) {
            return Some((agent, AiAgentEvidence::ProcessPath));
        }
    } else if let Some(script) = args.find(|a| !a.is_empty() && !a.starts_with('-'))
        && let Some(agent) = agent_named(&file_name(script))
    {
        return Some((agent, AiAgentEvidence::ProcessArgv));
    }
    // Claude Code's native install runs from `…/claude/versions/<version>` and only
    // says `claude` in its argv.
    argv0
        .as_deref()
        .and_then(agent_named)
        .map(|a| (a, AiAgentEvidence::ProcessArgv))
}

/// The AI agent behind a request: by the variables agents set in the environment of
/// the commands they run, which can also name the conversation, else by the nearest
/// agent process in `chain`. None of this is tamper-proof; it catches agents that
/// aren't hiding.
pub(crate) fn detect(
    chain: &[CallerProcess],
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<AiAgent> {
    let process = chain
        .iter()
        .find_map(|p| agent_of(p).map(|(agent, evidence)| (agent, evidence, p)));
    let found = |agent: &KnownAgent| {
        process
            .filter(|(a, ..)| a.name == agent.name)
            .map(|(.., p)| p)
    };
    // Variables leak into nested agents (Claude Code started from Cursor's terminal has
    // both), so the agent whose process is in the chain goes first.
    let in_chain = process.map(|(a, ..)| a);
    let agents = in_chain.into_iter().chain(
        AI_AGENTS
            .iter()
            .filter(|a| in_chain.is_none_or(|c| c.name != a.name)),
    );
    for agent in agents {
        let session = agent
            .sessions
            .iter()
            .find_map(|v| env(v).filter(|s| !s.is_empty()));
        if session.is_some() || agent.markers.iter().any(|v| env(v).is_some()) {
            return Some(AiAgent {
                name: agent.name.to_owned(),
                pid: found(agent).map(|p| p.pid),
                session,
                evidence: AiAgentEvidence::Env,
                vendor_signed: found(agent).and_then(|p| vendor_signed(agent, p)),
            });
        }
    }
    if process.is_none()
        && let Some(value) = env(GENERIC_AGENT_VAR).filter(|v| !v.is_empty())
    {
        return Some(AiAgent {
            name: generic_agent_name(&value),
            pid: None,
            session: None,
            evidence: AiAgentEvidence::Env,
            vendor_signed: None,
        });
    }
    let (agent, evidence, p) = process?;
    Some(AiAgent {
        name: agent.name.to_owned(),
        pid: Some(p.pid),
        session: None,
        evidence,
        vendor_signed: vendor_signed(agent, p),
    })
}

/// Whether `process` is signed by `agent`'s vendor: the team on macOS, the publisher
/// on Windows. `None` without a known signer for this platform.
fn vendor_signed(agent: &KnownAgent, process: &CallerProcess) -> Option<bool> {
    let signer = agent.signer.as_ref()?;
    let want = if cfg!(target_os = "macos") {
        signer.team_id
    } else if cfg!(windows) {
        signer.publisher
    } else {
        None
    }?;
    let Some(sig) = &process.signature else {
        return Some(false);
    };
    let got = if cfg!(target_os = "macos") {
        sig.team_id.as_deref()
    } else {
        sig.signer.as_deref()
    };
    Some(sig.valid && got == Some(want))
}

/// The value of `name` in `env`, a process's `KEY=value` environment.
pub(crate) fn env_var(env: &[std::ffi::OsString], name: &str) -> Option<String> {
    env.iter().find_map(|kv| {
        let (k, v) = kv.to_str()?.split_once('=')?;
        (k == name).then(|| v.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn process(name: &str, exe: Option<&str>, cmdline: &str) -> CallerProcess {
        CallerProcess {
            pid: 7,
            name: name.to_owned(),
            exe: exe.map(PathBuf::from),
            cmdline: cmdline.to_owned(),
            signature: None,
            user_id: None,
            user: None,
        }
    }

    #[test]
    fn ai_agents_match_cli_executables_only() {
        let agent = |name, exe, cmdline| {
            agent_of(&process(name, exe, cmdline)).map(|(a, evidence)| (a.name, evidence))
        };
        use AiAgentEvidence::*;
        assert_eq!(
            agent("claude", Some("/opt/homebrew/bin/claude"), "claude"),
            Some(("Claude Code", ProcessPath))
        );
        // The native install runs from a versioned path.
        assert_eq!(
            agent(
                "2.1.3",
                Some("/Users/j/.local/share/claude/versions/2.1.3"),
                "claude"
            ),
            Some(("Claude Code", ProcessArgv))
        );
        assert_eq!(
            agent("claude.exe", Some(r"C:\npm\claude.exe"), "claude.exe"),
            Some(("Claude Code", ProcessPath))
        );
        // Script CLIs run by an interpreter.
        assert_eq!(
            agent(
                "node",
                Some("/opt/homebrew/bin/node"),
                "node --no-warnings /opt/homebrew/bin/gemini"
            ),
            Some(("Gemini CLI", ProcessArgv))
        );
        assert_eq!(agent("goose", None, "goose"), Some(("Goose", ProcessName)));
        // Desktop apps with similar names are the user's.
        let claude_app = "/Applications/Claude.app/Contents/MacOS/Claude";
        assert_eq!(agent("Claude", Some(claude_app), claude_app), None);
        assert_eq!(agent("Cursor", None, "Cursor"), None);
        assert_eq!(agent("claudette", None, "claudette"), None);
        assert_eq!(agent("node", Some("/usr/bin/node"), "node server.js"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_signature_confirms_the_agent() {
        let claude = |team: Option<&str>, valid| CallerProcess {
            signature: Some(crate::CodeSignature {
                valid,
                team_id: team.map(str::to_owned),
                ..Default::default()
            }),
            ..process("claude", Some("/opt/homebrew/bin/claude"), "claude")
        };
        let signed = |p: CallerProcess| detect(&[p], &|_| None).and_then(|a| a.vendor_signed);
        assert_eq!(signed(claude(Some("Q6L2SF6YDW"), true)), Some(true));
        assert_eq!(
            signed(claude(Some("Q6L2SF6YDW"), false)),
            Some(false),
            "broken signature"
        );
        assert_eq!(
            signed(claude(Some("AAAAAAAAAA"), true)),
            Some(false),
            "someone else's"
        );
        assert_eq!(signed(claude(None, true)), Some(false), "ad-hoc");
        // No signer known for Aider: nothing to check.
        let aider = process("aider", Some("/opt/homebrew/bin/aider"), "aider");
        assert_eq!(signed(aider), None);
    }

    #[test]
    fn ai_agents_from_the_environment() {
        let chain = [
            process("ssh", Some("/usr/bin/ssh"), "ssh host"),
            process("claude", Some("/opt/homebrew/bin/claude"), "claude"),
        ];
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                vars.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let agent = detect(&chain, &env(&[("CLAUDE_CODE_SESSION_ID", "abc")])).expect("an agent");
        assert_eq!(agent.name, "Claude Code");
        assert_eq!(agent.session.as_deref(), Some("abc"));
        assert_eq!(agent.evidence, AiAgentEvidence::Env);
        assert_eq!(agent.pid, Some(7), "the agent's process is still found");

        let marker = detect(&[], &env(&[("CODEX_SANDBOX", "seatbelt")])).expect("an agent");
        assert_eq!(
            (marker.name.as_str(), marker.session, marker.pid),
            ("Codex", None, None)
        );

        // Kilo also sets opencode's marker.
        let kilo = detect(&[], &env(&[("OPENCODE", "1"), ("KILO_PID", "42")])).expect("an agent");
        assert_eq!(kilo.name, "Kilo Code");

        // Nested: the agent in the chain wins over another's leaked variables.
        let nested =
            detect(&chain, &env(&[("CURSOR_AGENT", "1"), ("CLAUDECODE", "1")])).expect("an agent");
        assert_eq!(nested.name, "Claude Code");

        // The generic convention, only when nothing specific matches.
        let generic =
            detect(&[], &env(&[("AI_AGENT", "github_copilot_vscode_agent")])).expect("an agent");
        assert_eq!(generic.name, "GitHub Copilot");
        let named = detect(&[], &env(&[("AI_AGENT", "crush")])).expect("an agent");
        assert_eq!(named.name, "Crush");

        let by_process = detect(&chain, &env(&[])).expect("an agent");
        assert_eq!(by_process.evidence, AiAgentEvidence::ProcessPath);
        assert!(detect(&chain[..1], &env(&[])).is_none());
    }
}
