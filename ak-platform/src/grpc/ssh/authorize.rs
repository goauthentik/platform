//! What an agent signs when it approves an `Authorize` request that ak-sysd sent through
//! an SSH agent tunnel. Both ends build the payload here so they cannot drift apart.

use crate::generated::agent_auth::AuthorizeRequest;

impl AuthorizeRequest {
    /// Every field the user was shown or the answer is remembered by, length-prefixed so
    /// no two requests encode alike.
    pub fn sig_payload(&self) -> Vec<u8> {
        let ctx = self.context.clone().unwrap_or_default();
        let mut out = Vec::new();
        for field in [
            self.nonce.as_slice(),
            self.service.as_bytes(),
            self.uid.as_bytes(),
            ctx.host.as_bytes(),
            ctx.user.as_bytes(),
            ctx.command.as_bytes(),
        ] {
            // Fixed width, so a 32-bit and a 64-bit end agree.
            let len = u64::try_from(field.len()).unwrap_or(u64::MAX);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(field);
        }
        out
    }
}

#[cfg(test)]
mod tests {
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
    fn sig_payload_covers_every_field_unambiguously() {
        let base = req("sudo", "u", "ls").sig_payload();
        assert_ne!(base, req("sudo", "u", "rm").sig_payload());
        assert_ne!(base, req("sudo-i", "u", "ls").sig_payload());
        // Shifting bytes between neighbouring fields must not collide.
        assert_ne!(
            req("ab", "c", "").sig_payload(),
            req("a", "bc", "").sig_payload()
        );
        let mut other_nonce = req("sudo", "u", "ls");
        other_nonce.nonce = vec![9];
        assert_ne!(base, other_nonce.sig_payload());
    }
}
