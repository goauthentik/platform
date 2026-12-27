use std::collections::BTreeSet;

use crate::{
    config::Settings,
    ssh::status::{SshConfig, SshStatus, SshStatusResponse},
    ui::{Badge, Tone},
};

pub fn status_badge(status: SshStatus) -> Badge {
    match status {
        SshStatus::Active => Badge::new("Active", Tone::Success),
        SshStatus::Partial => Badge::new("Partial", Tone::Warning),
        SshStatus::Unconfigured => Badge::new("Off", Tone::Muted),
        SshStatus::NotRunning => Badge::new("Stopped", Tone::Danger),
    }
}

/// The setup status card: a hint, and the agent `ssh` uses otherwise, if worth showing.
pub fn status_hint(status: &SshStatusResponse) -> (&'static str, Option<String>) {
    let hint = match status.status {
        SshStatus::Active => return ("SSH uses this agent for every host.", None),
        SshStatus::Partial => {
            "Your SSH config uses this agent for some hosts only. Other hosts use the agent below."
        }
        SshStatus::Unconfigured => {
            "Your SSH config doesn't use this agent yet. Other hosts use the agent below."
        }
        SshStatus::NotRunning => {
            return (
                "The SSH agent socket doesn't exist. Try restarting authentik Agent.",
                None,
            );
        }
    };
    (hint, status.identity_agent.clone())
}

pub fn ssh_config_snippet(socket: &str) -> String {
    format!("Host *\n    IdentityAgent \"{socket}\"")
}

pub fn profile_snippet(socket: &str) -> String {
    format!("IdentityAgent \"{socket}\"")
}

/// Sets the agent for the current shell, in the platform's default shell.
pub fn shell_snippet(socket: &str) -> String {
    if cfg!(windows) {
        format!("$env:SSH_AUTH_SOCK = \"{socket}\"")
    } else {
        format!("export SSH_AUTH_SOCK=\"{socket}\"")
    }
}

/// Hosts that always skip authentik, with where each comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    pub socket_path: Option<String>,
    pub hosts: Vec<(String, &'static str)>,
}

impl Fallback {
    pub fn new(config: &SshConfig, settings: &Settings) -> Self {
        let fallback = settings.ssh_fallback_agent.as_ref();
        let builtin = if settings.ssh.builtin_passthrough_hosts == Some(false) {
            Vec::new()
        } else {
            config.builtin_passthrough_hosts.clone()
        };
        // known_hosts lines start with the host name.
        let extra: BTreeSet<_> = fallback
            .map_or_default(|f| f.extra_passthrough_hosts.as_slice())
            .iter()
            .filter_map(|l| l.split_whitespace().next())
            .map(str::to_owned)
            .collect();
        Self {
            socket_path: fallback
                .map(|f| f.socket_path.clone())
                .filter(|s| !s.is_empty()),
            hosts: builtin
                .into_iter()
                .map(|h| (h, "Built-in"))
                .chain(extra.into_iter().map(|h| (h, "Added in Settings")))
                .collect(),
        }
    }

    pub fn intro(&self) -> String {
        let forwarded = match &self.socket_path {
            Some(path) => format!("Hosts not managed by authentik are forwarded to {path}."),
            None => "Hosts not managed by authentik aren't forwarded to another agent.".to_owned(),
        };
        format!("{forwarded} Change this in Settings.")
    }

    pub fn hosts_intro(&self) -> &'static str {
        if self.socket_path.is_some() {
            "These hosts always skip authentik:"
        } else {
            "These hosts always skip authentik, once a fallback agent is set:"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SshFallbackAgentConfig;

    #[test]
    fn fallback_hosts() {
        let config = SshConfig {
            socket_path: String::new(),
            profile_socket_paths: Default::default(),
            system_socket_path: None,
            builtin_passthrough_hosts: vec!["github.com".into()],
        };
        let mut settings = Settings {
            ssh_fallback_agent: Some(SshFallbackAgentConfig {
                socket_path: "/fb".into(),
                extra_passthrough_hosts: vec![
                    "a.example ssh-ed25519 AAAA".into(),
                    "a.example ssh-rsa AAAA".into(),
                ],
            }),
            ..Default::default()
        };
        let f = Fallback::new(&config, &settings);
        assert_eq!(f.socket_path.as_deref(), Some("/fb"));
        assert_eq!(
            f.hosts,
            vec![
                ("github.com".into(), "Built-in"),
                ("a.example".into(), "Added in Settings")
            ]
        );
        settings.ssh.builtin_passthrough_hosts = Some(false);
        assert_eq!(Fallback::new(&config, &settings).hosts.len(), 1);
    }
}
