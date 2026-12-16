//! Joining and leaving domains through sysd's ctrl socket. Changes need an
//! administrator, so on `PERMISSION_DENIED` the connection is elevated, which shows the
//! OS's administrator dialog, and the call is retried on it.

use ak_platform::{
    client::{elevate, sysd::Client},
    generated::sys_ctrl::{self, DomainEnrollRequest, system_ctrl_client::SystemCtrlClient},
    paths::SysdSocketID,
};
use tonic::{Status, transport::Channel};

use super::Result;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Domain {
    name: String,
    url: String,
    managed: bool,
    healthy: Option<bool>,
    active: bool,
}

async fn ctrl() -> Result<SystemCtrlClient<Channel>> {
    Ok(Client::new(SysdSocketID::CTRL)
        .await
        .map_err(|e| format!("sysd is not reachable: {e}"))?
        .ctrl())
}

fn message(status: &Status) -> String {
    status.message().to_owned()
}

/// [`elevate::as_admin`], with sysd's refusals shown by their message alone.
async fn as_admin<T, F, Fut>(prompt: &str, call: F) -> Result<T>
where
    F: Fn(SystemCtrlClient<Channel>) -> Fut,
    Fut: Future<Output = std::result::Result<tonic::Response<T>, Status>>,
{
    elevate::as_admin(prompt, call).await.map_err(|e| {
        e.downcast_ref::<Status>()
            .map_or_else(|| format!("{e:#}"), message)
    })
}

#[tauri::command]
pub(crate) async fn list_domains() -> Result<Vec<Domain>> {
    let res = ctrl()
        .await?
        .domain_list(())
        .await
        .map_err(|s| message(&s))?
        .into_inner();
    let active = res.active.map(|d| d.name);
    Ok(res
        .domains
        .into_iter()
        .map(|d| Domain {
            active: active.as_ref() == Some(&d.name),
            name: d.name,
            url: d.url,
            managed: d.managed,
            healthy: d.healthy,
        })
        .collect())
}

#[tauri::command]
pub(crate) async fn join_domain(name: String, authentik_url: String, token: String) -> Result<()> {
    let prompt = format!("An administrator must approve joining this device to {name}.");
    as_admin(&prompt, |mut c| {
        let req = DomainEnrollRequest {
            name: name.clone(),
            authentik_url: authentik_url.clone(),
            token: token.clone(),
        };
        async move { c.domain_enroll(req).await }
    })
    .await
    .map(|_| ())
}

#[tauri::command]
pub(crate) async fn leave_domain(name: String) -> Result<()> {
    let prompt = format!("An administrator must approve removing this device from {name}.");
    as_admin(&prompt, |mut c| {
        let req = sys_ctrl::Domain {
            name: name.clone(),
            ..Default::default()
        };
        async move { c.domain_unenroll(req).await }
    })
    .await
}
