use std::io::IsTerminal as _;

use ak_platform::{
    client::{elevate::as_admin, sysd::Client},
    generated::sys_ctrl::{Domain, DomainEnrollRequest},
    paths::SysdSocketID,
    tui,
};
use eyre::Result;

/// Reads an enrollment token: `AK_SYS_INSECURE_ENV_TOKEN` first, otherwise an
/// interactive password-style prompt (or a plain stdin line if not a TTY)
fn read_token() -> Result<String> {
    if let Ok(env_token) = std::env::var("AK_SYS_INSECURE_ENV_TOKEN")
        && !env_token.is_empty()
    {
        return Ok(env_token);
    }

    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(
            "Enter authentik enrollment token: ",
        )?)
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\n', '\r']).to_owned())
    }
}

pub async fn join(name: String, authentik_url: String) -> Result<()> {
    let req = DomainEnrollRequest {
        name,
        authentik_url,
        token: read_token()?,
    };
    let prompt = format!(
        "An administrator must approve joining this device to {}.",
        req.name
    );
    as_admin(&prompt, |mut c| {
        let req = req.clone();
        async move { c.domain_enroll(req).await }
    })
    .await?;
    Ok(())
}

pub async fn leave(name: String) -> Result<()> {
    let req = Domain {
        name,
        ..Default::default()
    };
    let prompt = format!(
        "An administrator must approve removing this device from {}.",
        req.name
    );
    as_admin(&prompt, |mut c| {
        let req = req.clone();
        async move { c.domain_unenroll(req).await }
    })
    .await
}

pub async fn list() -> Result<()> {
    let client = Client::new(SysdSocketID::CTRL).await?;
    let domains = client.ctrl().domain_list(()).await?.into_inner();
    tui::render_json(domains, "Domains", false)
}
