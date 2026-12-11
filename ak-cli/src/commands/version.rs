use ak_meta::full_version;
use ak_platform::{
    generated::ping::ping_client::PingClient,
    grpc::grpc_endpoint,
    paths::{AgentSocketID, SysdSocketID, agent_socket_path, sysd_socket_path},
    string::PlatformString,
};
use eyre::Result;
use ratatui::text::Line;

use crate::{App, format};

#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn version(app: App) -> Result<()> {
    let user_version = agent_version(PlatformString::new_with_default(
        app.args
            .socket
            .unwrap_or(agent_socket_path(AgentSocketID::Default)?.for_current()),
    ))
    .await;
    let system_version = agent_version(sysd_socket_path(SysdSocketID::Default)).await;
    let versions = vec![
        format!("authentik Agent CLI: {}", full_version()),
        format!("Agent: {}", user_version),
        format!("System: {}", system_version),
    ];
    for line in &versions {
        println!("{}", Line::styled(line, format::inline_style()));
    }
    Ok(())
}

async fn agent_version(p: PlatformString) -> String {
    let c = match grpc_endpoint(p.for_current()).await {
        Ok(c) => c,
        Err(e) => return format!("{e:?}"),
    };
    let res = match PingClient::new(c).ping(()).await {
        Ok(res) => res,
        Err(e) => return format!("{e:?}"),
    }
    .into_inner();
    format!("{} (Server {})", res.version, res.server_version)
}
