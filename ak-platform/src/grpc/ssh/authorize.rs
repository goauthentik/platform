//! What an agent signs when it approves an `Authorize` request that ak-sysd sent through
//! an SSH agent tunnel. Both ends build the payload here so they cannot drift apart.

use crate::generated::agent_auth::AuthorizeRequest;

/// Every field the user was shown or the answer is remembered by, each length-prefixed
/// so no two different requests encode to the same bytes.
pub fn authorize_sig_payload(req: &AuthorizeRequest) -> Vec<u8> {
    let ctx = req.context.clone().unwrap_or_default();
    let mut out = Vec::new();
    for field in [
        req.nonce.as_slice(),
        req.service.as_bytes(),
        req.uid.as_bytes(),
        ctx.host.as_bytes(),
        ctx.user.as_bytes(),
        ctx.command.as_bytes(),
    ] {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::authorize_sig_payload;
    use crate::generated::agent_auth::{AuthorizeContext, AuthorizeRequest};

    fn req(service: &str, uid: &str, command: &str) -> AuthorizeRequest {
        AuthorizeRequest {
            service: service.into(),
            uid: uid.into(),
            nonce: vec![1, 2, 3],
            context: Some(AuthorizeContext {
                command: command.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn authorize_sig_payload_covers_every_field_unambiguously() {
        let base = authorize_sig_payload(&req("sudo", "u", "ls"));
        assert_ne!(base, authorize_sig_payload(&req("sudo", "u", "rm")));
        assert_ne!(base, authorize_sig_payload(&req("sudo-i", "u", "ls")));
        // Shifting bytes between neighbouring fields must not collide.
        assert_ne!(
            authorize_sig_payload(&req("ab", "c", "")),
            authorize_sig_payload(&req("a", "bc", ""))
        );
        let mut other_nonce = req("sudo", "u", "ls");
        other_nonce.nonce = vec![9];
        assert_ne!(base, authorize_sig_payload(&other_nonce));
    }
}
