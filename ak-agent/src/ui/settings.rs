//! Editing the user's settings by path, as the settings page's controls do.

use eyre::Result;
use serde_json::{Map, Value};

use crate::config::{Settings, SettingsView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Remember,
    Ssh,
    General,
    Experimental,
}

impl Section {
    pub const ALL: [Self; 4] = [Self::Remember, Self::Ssh, Self::General, Self::Experimental];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Remember => "Remember decisions",
            Self::Ssh => "SSH agent",
            Self::General => "General",
            Self::Experimental => "Experimental",
        }
    }
}

/// An operation whose answers are remembered: its key, label, and default allow and deny
/// seconds, from `AuthorizationSettings::remember`.
pub const REMEMBER: [(&str, &str, u64, u64); 5] = [
    ("whoami", "Reading account info", 0, 0),
    ("current_token", "Handing out the session token", 300, 900),
    (
        "token_exchange",
        "Getting a token for an application",
        1800,
        1,
    ),
    ("ssh_login", "Logging in to an SSH host", 1800, 300),
    ("authorize", "Other approvals", 7200, 300),
];

/// A boolean setting with a switch.
pub struct Toggle {
    pub path: &'static [&'static str],
    pub label: &'static str,
    pub hint: &'static str,
    pub default: bool,
}

pub const SERVE_SSH: Toggle = Toggle {
    path: &["ssh", "enabled"],
    label: "Serve the SSH agent",
    hint: "Takes effect after authentik Agent restarts.",
    default: true,
};

pub const AGENT_TUNNEL: Toggle = Toggle {
    path: &["ssh", "agent_tunnel"],
    label: "Agent tunnel",
    hint: "Lets remote hosts you SSH into with agent forwarding call this agent. Prompts still \
           apply.",
    default: true,
};

pub const BUILTIN_PASSTHROUGH: Toggle = Toggle {
    path: &["ssh", "builtin_passthrough_hosts"],
    label: "Pass through github.com and gitlab.com",
    hint: "Send them straight to the fallback agent.",
    default: true,
};

pub const UPDATE_CHECK: Toggle = Toggle {
    path: &["telemetry", "update_check"],
    label: "Check for updates",
    hint: "Look for new releases of authentik Agent.",
    default: true,
};

pub const DEBUG: Toggle = Toggle {
    path: &["debug"],
    label: "Debug mode",
    hint: "Log at trace level and show the Diagnostics page, for troubleshooting.",
    default: false,
};

pub const CUSTOM_PROMPT: Toggle = Toggle {
    path: &["experimental", "custom_prompt"],
    label: "authentik prompt (preview)",
    hint: if cfg!(target_os = "macos") {
        "Shows the requesting app, its code signature, the command you ran and the processes in \
         between, with Touch ID built in. Off uses the standard macOS dialog."
    } else {
        "Shows the requesting app, the command you ran and the processes in between. Off uses your \
         desktop's standard dialog."
    },
    default: false,
};

pub const FALLBACK_PATH: &[&str] = &["ssh_fallback_agent"];

pub fn remember_path(op: &'static str, kind: &'static str) -> [&'static str; 4] {
    ["authorization", "remember", op, kind]
}

/// The settings as JSON trees, so the page can read and change them by path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    user: Value,
    policy: Value,
    effective: Value,
}

fn get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |v, k| v.get(k))
}

impl Editor {
    pub fn new(view: &SettingsView) -> Self {
        Self {
            user: serde_json::to_value(&view.user).unwrap_or_default(),
            policy: serde_json::to_value(&view.policy).unwrap_or_default(),
            effective: serde_json::to_value(&view.effective).unwrap_or_default(),
        }
    }

    pub fn effective(&self) -> Settings {
        serde_json::from_value(self.effective.clone()).unwrap_or_default()
    }

    /// Set by the administrator, so it can't be changed.
    pub fn locked(&self, path: &[&str]) -> bool {
        get(&self.policy, path).is_some()
    }

    pub fn toggle(&self, t: &Toggle) -> bool {
        get(&self.effective, t.path)
            .and_then(Value::as_bool)
            .unwrap_or(t.default)
    }

    /// What the user set, not the effective value, so an empty field shows the default.
    pub fn user_u64(&self, path: &[&str]) -> Option<u64> {
        get(&self.user, path).and_then(Value::as_u64)
    }

    /// Most the administrator allows.
    pub fn policy_u64(&self, path: &[&str]) -> Option<u64> {
        get(&self.policy, path).and_then(Value::as_u64)
    }

    pub fn fallback_socket(&self) -> String {
        self.effective()
            .ssh_fallback_agent
            .map_or_default(|f| f.socket_path)
    }

    pub fn extra_passthrough_hosts(&self) -> String {
        self.effective()
            .ssh_fallback_agent
            .map_or_default(|f| f.extra_passthrough_hosts.join("\n"))
    }

    /// The user's settings with `path` set. `None` removes it, so the default applies.
    pub fn with(&self, path: &[&str], value: Option<Value>) -> Result<Settings> {
        let mut user = self.user.clone();
        let (key, parents) = path
            .split_last()
            .ok_or_else(|| eyre::eyre!("empty settings path"))?;
        let mut node = &mut user;
        for k in parents {
            if !node.is_object() {
                *node = Value::Object(Map::new());
            }
            node = node
                .as_object_mut()
                .ok_or_else(|| eyre::eyre!("not an object"))?
                .entry(*k)
                .or_insert_with(|| Value::Object(Map::new()));
        }
        if !node.is_object() {
            *node = Value::Object(Map::new());
        }
        let parent = node
            .as_object_mut()
            .ok_or_else(|| eyre::eyre!("not an object"))?;
        match value {
            Some(v) => {
                parent.insert((*key).to_owned(), v);
            }
            None => {
                parent.remove(*key);
            }
        }
        Ok(serde_json::from_value(user)?)
    }

    /// A switch only writes the value when it differs from the default.
    pub fn with_toggle(&self, t: &Toggle, on: bool) -> Result<Settings> {
        self.with(t.path, (on != t.default).then_some(Value::Bool(on)))
    }

    /// The fallback agent with one field changed; removed entirely without a socket.
    pub fn with_fallback(
        &self,
        socket_path: Option<String>,
        extra_hosts: Option<&str>,
    ) -> Result<Settings> {
        let current = get(&self.user, FALLBACK_PATH);
        let mut socket = current
            .and_then(|f| f.get("socket_path"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut hosts: Vec<String> = current
            .and_then(|f| f.get("extra_passthrough_hosts"))
            .and_then(|h| serde_json::from_value(h.clone()).ok())
            .unwrap_or_default();
        if let Some(s) = socket_path {
            s.trim().clone_into(&mut socket);
        }
        if let Some(h) = extra_hosts {
            hosts = h
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
        }
        let value = (!socket.is_empty()).then(
            || serde_json::json!({ "socket_path": socket, "extra_passthrough_hosts": hosts }),
        );
        self.with(FALLBACK_PATH, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(user: Value, policy: Value) -> Editor {
        let user: Settings = serde_json::from_value(user).unwrap();
        let policy: Settings = serde_json::from_value(policy).unwrap();
        Editor::new(&SettingsView {
            effective: user.clone(),
            user,
            policy,
        })
    }

    #[test]
    fn toggles_write_only_non_defaults() {
        let e = editor(serde_json::json!({ "debug": true }), serde_json::json!({}));
        assert!(e.toggle(&DEBUG));
        assert_eq!(e.with_toggle(&DEBUG, false).unwrap().debug, None);
        let s = e.with_toggle(&AGENT_TUNNEL, false).unwrap();
        assert_eq!(s.ssh.agent_tunnel, Some(false));
        assert_eq!(s.debug, Some(true));
    }

    #[test]
    fn nested_numbers_and_locks() {
        let e = editor(
            serde_json::json!({}),
            serde_json::json!({ "authorization": { "remember": { "ssh_login": { "allow": 60 } } } }),
        );
        let path = remember_path("ssh_login", "allow");
        assert!(e.locked(&path));
        assert_eq!(e.policy_u64(&path), Some(60));
        let s = e.with(&path, Some(30.into())).unwrap();
        assert_eq!(s.authorization.remember.ssh_login.allow, Some(30));
    }

    #[test]
    fn fallback() {
        let e = editor(serde_json::json!({}), serde_json::json!({}));
        let s = e.with_fallback(None, Some("a b")).unwrap();
        assert_eq!(s.ssh_fallback_agent, None);
        let s = e.with_fallback(Some(" /sock ".into()), None).unwrap();
        assert_eq!(s.ssh_fallback_agent.unwrap().socket_path, "/sock");
    }
}
