//! Hands sysd an authorization to authorize the right on.

use eyre::Result;
use security_framework::authorization::Authorization;
use tonic::transport::Channel;

use super::Exchange;
use crate::generated::sys_ctrl::system_ctrl_client::SystemCtrlClient;

/// sysd authorizes the right on our authorization, with the dialog in our session, as
/// in Apple's `EvenBetterAuthorizationSample`. The authorization must stay alive until
/// then, and isn't `Send`, so it all runs on a blocking thread.
pub(super) async fn elevate(ctrl: SystemCtrlClient<Channel>, prompt: String) -> Result<()> {
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let auth = Authorization::default()?;
        let form = auth.make_external_form()?;
        let token = form
            .bytes
            .iter()
            .map(|b| u8::from_ne_bytes(b.to_ne_bytes()))
            .collect();
        let result = rt.block_on(async {
            let mut exchange = Exchange::start(ctrl, token, prompt).await?;
            exchange.finish().await
        });
        drop(auth);
        result
    })
    .await?
}
