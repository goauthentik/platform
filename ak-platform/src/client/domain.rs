//! Joining and leaving domains through sysd's ctrl socket.
//!
//! Changes need an administrator, so on `PERMISSION_DENIED` the connection is elevated, which shows
//! the OS's administrator dialog, and the call is retried on it.

use eyre::{Result, eyre};
use tonic::{Status, transport::Channel};

use crate::{
    client::{elevate, sysd::Client},
    generated::sys_ctrl::{self, DomainEnrollRequest, system_ctrl_client::SystemCtrlClient},
    paths::SysdSocketID,
};

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Domain {
    pub name: String,
    pub url: String,
    pub managed: bool,
    pub healthy: Option<bool>,
    pub active: bool,
}

async fn ctrl() -> Result<SystemCtrlClient<Channel>> {
    Ok(Client::new(SysdSocketID::CTRL)
        .await
        .map_err(|e| eyre!("sysd is not reachable: {e}"))?
        .ctrl())
}

/// sysd's refusals are meant to be shown to the user as they are.
fn message(status: &Status) -> eyre::Report {
    eyre!("{}", status.message())
}

/// [`elevate::as_admin`], with sysd's refusals shown by their message alone.
async fn as_admin<T, F, Fut>(prompt: &str, call: F) -> Result<T>
where
    F: Fn(SystemCtrlClient<Channel>) -> Fut,
    Fut: Future<Output = std::result::Result<tonic::Response<T>, Status>>,
{
    elevate::as_admin(prompt, call)
        .await
        .map_err(|e| match e.downcast_ref::<Status>() {
            Some(s) => message(s),
            None => e,
        })
}

pub async fn list() -> Result<Vec<Domain>> {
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

pub async fn join(name: String, authentik_url: String, token: String) -> Result<()> {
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

pub async fn leave(name: String) -> Result<()> {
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
