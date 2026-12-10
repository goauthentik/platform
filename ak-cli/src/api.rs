pub use ak_api_cli::ApiArgs;
use ak_meta::user_agent;
use ak_platform::generated::{
    agent::RequestHeader,
    agent_auth::{CurrentTokenRequest, current_token_request::Type},
};
use authentik_client::apis::configuration::Configuration;
use eyre::{Result, WrapErr as _};

#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn exec_api_command(mut app: super::App, cmd: &ApiArgs) -> Result<()> {
    let profile = app.profile().await;
    let res = app
        .user()
        .await?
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

    let config = Configuration {
        base_path: format!("{}/api/v3", res.url),
        bearer_access_token: Some(res.raw),
        user_agent: Some(user_agent()),
        ..Default::default()
    };
    let out = cmd.execute(&config).await.wrap_err("API command failed")?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
