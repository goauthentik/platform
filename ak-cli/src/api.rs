pub use ak_api_cli::ApiArgs;
use ak_meta::user_agent;
use ak_platform::generated::{
    agent::RequestHeader,
    agent_auth::{CurrentTokenRequest, current_token_request::Type},
};
use authentik_client::apis::configuration::Configuration;
use eyre::{Result, WrapErr as _, eyre};

#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn exec_api_command(mut app: super::App, cmd: &ApiArgs) -> Result<()> {
    let profile = app.profile().await;
    let client = app.user().await?;
    // With an explicit token only the URL is needed, which doesn't require authorizing the CLI.
    let (url, token) = if cmd.api_token.is_some() {
        let res = client
            .clone()
            .ctrl()
            .list_profiles(())
            .await
            .wrap_err("failed to list profiles")?
            .into_inner();
        let url = res
            .profiles
            .into_iter()
            .find(|p| p.name == profile)
            .map(|p| p.authentik_url)
            .ok_or_else(|| eyre!("profile {profile} not found"))?;
        (url, None)
    } else {
        let res = client
            .clone()
            .auth()
            .get_current_token(CurrentTokenRequest {
                header: Some(RequestHeader { profile }),
                r#type: i32::from(Type::Verified),
                caller_pid: 0,
            })
            .await
            .wrap_err("failed to get API access token")?
            .into_inner();
        (res.url, Some(res.raw))
    };

    let config = Configuration {
        base_path: format!("{}/api/v3", url.trim_end_matches('/')),
        bearer_access_token: token,
        user_agent: Some(user_agent()),
        ..Default::default()
    };
    let out = cmd.execute(&config).await.wrap_err("API command failed")?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
