use ak_platform::{
    generated::{agent::RequestHeader, agent_auth::WhoAmIRequest},
    grpc::assert_response_valid,
};
use eyre::{Report, Result, eyre};
use tonic::Code;

use crate::{App, format};

pub async fn whoami(mut app: App) -> Result<()> {
    let profile = app.profile().await;
    let res = app
        .clone()
        .user()
        .await?
        .auth()
        .who_am_i(WhoAmIRequest {
            header: Some(RequestHeader {
                profile: profile.clone(),
            }),
        })
        .await
        .map_err(|err| {
            if err.code() == Code::NotFound {
                eyre!(
                    "profile \"{profile}\" not found; run `ak s` to switch profiles or `ak config \
                     setup --authentik-url <url>` to configure one"
                )
            } else {
                Report::new(err).wrap_err("whoami RPC failed")
            }
        })?
        .into_inner();
    assert_response_valid(res.header)?;
    format::render_json(
        serde_json::from_str::<serde_json::Value>(&res.body)?,
        "User Information",
        app.args.json,
    )
}
