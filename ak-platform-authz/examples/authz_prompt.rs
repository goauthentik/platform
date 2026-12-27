use std::time::Duration;

use ak_platform::{log::LogBuilder, net::server::creds::ProcCredentials, string::PlatformString};
use ak_platform_authz::{AuthorizeAction, Caller, Operation, PromptAccount};
use eyre::{OptionExt, Result};

#[tokio::main]
async fn main() -> Result<()> {
    LogBuilder::new(PlatformString::new())
        .force_stdout(true)
        .enable();
    let operation = match std::env::args().nth(1).as_deref() {
        None | Some("authorize") => Operation::Authorize,
        Some("whoami") => Operation::WhoAmI,
        Some("current-token") => Operation::CurrentToken,
        Some("token-exchange") => Operation::TokenExchange,
        Some("ssh-login") => Operation::SshLogin,
        Some(other) => {
            eprintln!("unknown operation {other}");
            std::process::exit(2);
        }
    };
    // Prompt on behalf of the shell that started us, like a real caller.
    let parent = Caller::from_pid(std::process::id())
        .chain
        .get(1)
        .map(|p| p.pid)
        .ok_or_eyre("no parent process")?;
    let creds = ProcCredentials::new(Some(parent.into()));
    let res = AuthorizeAction::build(operation)
        .with_message(|_| Ok(PlatformString::new_with_default("authz prompt")))
        .with_success_timeout(Duration::from_hours(1))
        .with_denied_timeout(Duration::from_mins(5))
        // authentik's own prompt instead of the system dialog (macOS, Linux).
        .with_custom_prompt(std::env::var_os("AK_CUSTOM_PROMPT").is_some())
        .with_target("Login", "sudo on prod-db-01")
        .with_account(Some(PromptAccount {
            profile: "work".to_owned(),
            username: "jdoe".to_owned(),
            authentik_url: "https://auth.example.com".to_owned(),
        }))
        .with_detail("Host", "prod-db-01")
        .with_detail("Host command", "sudo systemctl restart postgresql")
        .with_note(
            "Allowing this approves sudo on prod-db-01, not just this command: further commands \
             may run without asking again.",
        )
        .prompt(creds)
        .await;
    eprintln!("Authz result: {res:?}");
    Ok(())
}
