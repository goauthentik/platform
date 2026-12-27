//! What authentik's own prompts show, the same on every platform that has one.

use ak_platform_authz_caller::Caller;
use serde::{Deserialize, Serialize};

use crate::{AuthDetail, Operation, sys::AuthorizationRequest};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomPrompt {
    /// The question the prompt asks, e.g. "Allow SSH sign-in?".
    pub title: String,
    /// One sentence on who wants what, below the title.
    pub message: String,
    pub requesting_app: String,
    /// authentik server the account is on.
    pub authentik_host: String,
    pub username: String,
    /// Name of the agent profile.
    pub profile_name: String,
    /// Command line of what the user ran, e.g. `git push`.
    pub command: String,
    pub caller: Caller,
    /// What the requester said about the request.
    pub details: Vec<AuthDetail>,
    /// A caveat shown below the details. Empty to show none.
    pub note: String,
}

impl CustomPrompt {
    /// The prompt's question and the sentence below it.
    fn wording(operation: Operation, app: &str, target: &str) -> (String, String) {
        let (title, message) = match operation {
            Operation::WhoAmI => (
                "Allow access to your account info?",
                format!("{app} wants to read your authentik account info."),
            ),
            Operation::CurrentToken => (
                "Allow access to your session?",
                format!("{app} wants to use your authentik session."),
            ),
            // The target is the host's public key, not a name; the command shows the host.
            Operation::SshLogin => (
                "Allow SSH sign-in?",
                format!("{app} wants to use your authentik account to sign in to an SSH host."),
            ),
            Operation::TokenExchange => (
                "Allow sign-in?",
                format!("{app} wants to use your authentik account to sign in to {target}."),
            ),
            // A service the caller names, e.g. "sudo on host": approving it isn't a sign-in.
            Operation::Authorize => {
                return (
                    format!("Allow access to {target}?"),
                    format!("{app} wants your authentik account to approve {target}."),
                );
            }
        };
        (title.to_owned(), message)
    }
}

impl From<AuthorizationRequest> for CustomPrompt {
    fn from(req: AuthorizationRequest) -> Self {
        let caller = req.caller;
        let requesting_app = caller
            .app
            .as_ref()
            .map(|a| a.name.clone())
            .or_else(|| caller.chain.first().map(|p| p.name.clone()))
            .unwrap_or_else(|| "An app".to_owned());
        let (title, message) = Self::wording(req.operation, &requesting_app, &req.target);
        let account = req.account.unwrap_or_default();
        Self {
            title,
            message,
            requesting_app,
            authentik_host: url::Url::parse(&account.authentik_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or(account.authentik_url),
            username: account.username,
            profile_name: account.profile,
            command: caller.user_command().map_or_default(|p| p.cmdline.clone()),
            caller,
            details: req.details,
            note: req.note.unwrap_or_default(),
        }
    }
}
