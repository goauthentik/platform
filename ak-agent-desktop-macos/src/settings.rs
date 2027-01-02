//! The settings window: what its controls show, and saving what they change.

use ak_agent::{
    config::{Settings as AgentSettings, SettingsView},
    ui::settings::{
        AGENT_TUNNEL, BUILTIN_PASSTHROUGH, CUSTOM_PROMPT, DEBUG, Editor, FALLBACK_PATH, REMEMBER,
        SERVE_SSH, Toggle, UPDATE_CHECK, remember_path,
    },
};
use eyre::{Result, eyre};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ToggleId {
    ServeSsh,
    AgentTunnel,
    BuiltinPassthrough,
    UpdateCheck,
    Debug,
    CustomPrompt,
}

impl ToggleId {
    const fn toggle(self) -> &'static Toggle {
        match self {
            Self::ServeSsh => &SERVE_SSH,
            Self::AgentTunnel => &AGENT_TUNNEL,
            Self::BuiltinPassthrough => &BUILTIN_PASSTHROUGH,
            Self::UpdateCheck => &UPDATE_CHECK,
            Self::Debug => &DEBUG,
            Self::CustomPrompt => &CUSTOM_PROMPT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ToggleSetting {
    pub id: ToggleId,
    pub label: String,
    pub hint: String,
    pub on: bool,
    /// Set by the administrator.
    pub locked: bool,
}

impl ToggleSetting {
    fn new(editor: &Editor, id: ToggleId) -> Self {
        let t = id.toggle();
        Self {
            id,
            label: t.label.to_owned(),
            hint: t.hint.to_owned(),
            on: editor.toggle(t),
            locked: editor.locked(t.path),
        }
    }
}

/// Which answer to a prompt is remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Answer {
    Allow,
    Deny,
}

impl Answer {
    const fn key(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
}

/// How long an answer is remembered, in seconds.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RememberTime {
    /// Unset uses the default.
    pub value: Option<u64>,
    pub default: u64,
    /// The most the administrator permits.
    pub max: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RememberSetting {
    pub operation: String,
    pub label: String,
    pub allow: RememberTime,
    pub deny: RememberTime,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SettingsState {
    pub remember: Vec<RememberSetting>,
    pub serve_ssh: ToggleSetting,
    pub agent_tunnel: ToggleSetting,
    pub builtin_passthrough: ToggleSetting,
    pub update_check: ToggleSetting,
    pub debug: ToggleSetting,
    pub custom_prompt: ToggleSetting,
    pub fallback_socket: String,
    /// `known_hosts` lines.
    pub fallback_hosts: String,
    pub fallback_locked: bool,
}

impl SettingsState {
    pub fn new(view: &SettingsView) -> Self {
        let e = Editor::new(view);
        let time = |operation, answer: Answer, default| {
            let path = remember_path(operation, answer.key());
            RememberTime {
                value: e.user_u64(&path),
                default,
                max: e.policy_u64(&path),
            }
        };
        Self {
            remember: REMEMBER
                .into_iter()
                .map(|(operation, label, allow, deny)| RememberSetting {
                    operation: operation.to_owned(),
                    label: label.to_owned(),
                    allow: time(operation, Answer::Allow, allow),
                    deny: time(operation, Answer::Deny, deny),
                })
                .collect(),
            serve_ssh: ToggleSetting::new(&e, ToggleId::ServeSsh),
            agent_tunnel: ToggleSetting::new(&e, ToggleId::AgentTunnel),
            builtin_passthrough: ToggleSetting::new(&e, ToggleId::BuiltinPassthrough),
            update_check: ToggleSetting::new(&e, ToggleId::UpdateCheck),
            debug: ToggleSetting::new(&e, ToggleId::Debug),
            custom_prompt: ToggleSetting::new(&e, ToggleId::CustomPrompt),
            fallback_socket: e.fallback_socket(),
            fallback_hosts: e.extra_passthrough_hosts(),
            fallback_locked: e.locked(FALLBACK_PATH),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SettingsChange {
    Toggle {
        id: ToggleId,
        on: bool,
    },
    Remember {
        operation: String,
        answer: Answer,
        seconds: Option<u64>,
    },
    FallbackSocket {
        path: String,
    },
    FallbackHosts {
        hosts: String,
    },
}

impl SettingsChange {
    pub fn apply(self, view: &SettingsView) -> Result<AgentSettings> {
        let editor = Editor::new(view);
        match self {
            Self::Toggle { id, on } => editor.with_toggle(id.toggle(), on),
            Self::Remember {
                operation,
                answer,
                seconds,
            } => {
                let (operation, ..) = REMEMBER
                    .into_iter()
                    .find(|(o, ..)| *o == operation)
                    .ok_or_else(|| eyre!("unknown operation '{operation}'"))?;
                editor.with(
                    &remember_path(operation, answer.key()),
                    seconds.map(serde_json::Value::from),
                )
            }
            Self::FallbackSocket { path } => editor.with_fallback(Some(path), None),
            Self::FallbackHosts { hosts } => editor.with_fallback(None, Some(&hosts)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(user: AgentSettings) -> SettingsView {
        SettingsView {
            effective: user.clone(),
            policy: AgentSettings::default(),
            user,
        }
    }

    #[test]
    fn changes_show_up_in_settings() -> Result<()> {
        let mut v = view(AgentSettings::default());
        for change in [
            SettingsChange::Toggle {
                id: ToggleId::Debug,
                on: true,
            },
            SettingsChange::Remember {
                operation: "ssh_login".to_owned(),
                answer: Answer::Deny,
                seconds: Some(60),
            },
            SettingsChange::FallbackSocket {
                path: "/tmp/agent.sock".to_owned(),
            },
            SettingsChange::FallbackHosts {
                hosts: "git.example.com ssh-ed25519 AAAA\n".to_owned(),
            },
        ] {
            v = view(change.apply(&v)?);
        }
        let s = SettingsState::new(&v);
        assert!(s.debug.on);
        let ssh = s
            .remember
            .iter()
            .find(|r| r.operation == "ssh_login")
            .ok_or_else(|| eyre!("no ssh_login"))?;
        assert_eq!((ssh.allow.value, ssh.deny.value), (None, Some(60)));
        assert_eq!(s.fallback_socket, "/tmp/agent.sock");
        assert_eq!(s.fallback_hosts, "git.example.com ssh-ed25519 AAAA");
        Ok(())
    }

    #[test]
    fn unknown_operations_are_refused() {
        let change = SettingsChange::Remember {
            operation: "nope".to_owned(),
            answer: Answer::Allow,
            seconds: None,
        };
        assert!(change.apply(&view(AgentSettings::default())).is_err());
    }
}
