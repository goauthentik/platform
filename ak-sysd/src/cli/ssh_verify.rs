use ak_platform::{
    client::sysd::Client, generated::sys_auth::SshCertAuthRequest, paths::SysdSocketID,
};
use eyre::Result;

/// Used as an OpenSSH `AuthorizedPrincipalsCommand`.
///
/// On any failure, prints nothing and returns without propagating an error —
/// sshd must never be blocked by this command failing, mirroring Go's
/// `ssh_verify.go` `Run` (which only logs a warning and returns nil).
pub async fn verify(user: String, b64key: String, typ: String) {
    // sshd calls this for every offered key; only certs can carry our token
    if !typ.ends_with("-cert-v01@openssh.com") {
        return;
    }
    if let Err(e) = validate(&user, &b64key, &typ).await {
        tracing::warn!("failed to verify ssh cert: {e:?}");
    }
}

#[expect(clippy::print_stdout, reason = "CLI output")]
async fn validate(user: &str, b64key: &str, typ: &str) -> Result<()> {
    Client::new(SysdSocketID::Default)
        .await?
        .auth_token()
        .ssh_cert_auth(SshCertAuthRequest {
            user: user.to_owned(),
            b64key: b64key.to_owned(),
            r#type: typ.to_owned(),
        })
        .await?
        .into_inner()
        .lines
        .iter()
        .for_each(|l| {
            println!("{l}");
        });
    Ok(())
}
