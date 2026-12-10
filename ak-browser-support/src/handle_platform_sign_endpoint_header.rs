use ak_platform::{
    generated::sys_platform::PlatformEndpointRequest,
    paths::{AgentSocketID, agent_socket_path},
};
use eyre::{Result, WrapErr as _};
use serde_json::Value;

use crate::{
    models::{Message, Response},
    path_handler::PathHandler,
};

impl PathHandler {
    pub(crate) async fn handle_platform_sign_endpoint_header(
        &self,
        msg: Message,
    ) -> Result<Response> {
        let challenge = msg
            .data
            .get("challenge")
            .and_then(|ch| ch.as_str())
            .ok_or_else(|| eyre::eyre!("No challenge"))?;
        let signed_response = self
            .system_client
            .clone()
            .platform()
            .signed_endpoint_header(PlatformEndpointRequest {
                challenge: challenge.to_owned(),
                profile: msg.profile.clone(),
                agent_socket: agent_socket_path(AgentSocketID::Default)?.for_current(),
            })
            .await
            .wrap_err("failed to sign endpoint header")?
            .into_inner();
        let mut res = Response::in_response_to(&msg);
        res.data.insert(
            "response".to_owned(),
            Value::String(signed_response.message),
        );
        Ok(res)
    }
}
