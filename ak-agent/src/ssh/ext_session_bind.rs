use ssh_agent_lib::ssh_encoding::{Decode as _, Encode as _};
use ssh_agent_lib::{
    error::AgentError,
    proto::{Extension, extension::message::SessionBind},
};

use crate::ssh::txn::SSHAgentTransaction;

pub const EXT_OPENSSH_SESSION_BIND: &str = "session-bind@openssh.com";
const SSH_MSG_USERAUTH_REQUEST: u8 = 50;

impl SSHAgentTransaction {
    pub async fn handle_session_bind(
        &mut self,
        ext: &Extension,
    ) -> Result<Option<Extension>, AgentError> {
        let raw = ext.details.as_ref();
        let bind = SessionBind::decode(&mut &raw[..]).map_err(AgentError::other)?;

        bind.verify_signature().map_err(AgentError::other)?;

        if bind.session_id.len() > 128 {
            return Err(AgentError::other(std::io::Error::other(
                "session_id exceeds maximum length of 128 bytes",
            )));
        }

        tracing::debug!(
            ssh_host_key = bind.host_key.algorithm().to_string(),
            ssh_forwarding = bind.is_forwarding,
            "ssh-agent: session-bind successful"
        );

        self.host_key = Some(bind.host_key);
        self.session_id = Some(bind.session_id);

        Ok(None)
    }
}

/// Session id and (for `publickey-hostbound-v00@openssh.com`) server host key
/// blob from signed data that is an SSH userauth request (RFC 4252 §7,
/// OpenSSH PROTOCOL §2.5). `None` for anything else, e.g. SSHSIG.
fn parse_userauth(mut data: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let r = &mut data;
    let session_id = Vec::<u8>::decode(r).ok()?;
    if u8::decode(r).ok()? != SSH_MSG_USERAUTH_REQUEST {
        return None;
    }
    let _user = Vec::<u8>::decode(r).ok()?;
    let _service = Vec::<u8>::decode(r).ok()?;
    let hostbound = match Vec::<u8>::decode(r).ok()?.as_slice() {
        b"publickey" => false,
        b"publickey-hostbound-v00@openssh.com" => true,
        _ => return None,
    };
    if u8::decode(r).ok()? == 0 {
        return None;
    }
    let _alg = Vec::<u8>::decode(r).ok()?;
    let _key = Vec::<u8>::decode(r).ok()?;
    let host_key = if hostbound {
        Some(Vec::<u8>::decode(r).ok()?)
    } else {
        None
    };
    r.is_empty().then_some((session_id, host_key))
}

impl SSHAgentTransaction {
    /// Refuses to sign a userauth request for a session other than the one ssh
    /// bound this connection to, so a host we forward the agent to can't use
    /// it to log in elsewhere. Unbound connections and non-userauth data pass.
    pub fn check_session_bound(&self, data: &[u8]) -> Result<(), AgentError> {
        let (Some(bound_id), Some((session_id, host_key))) =
            (&self.session_id, parse_userauth(data))
        else {
            return Ok(());
        };
        if &session_id != bound_id {
            return Err(AgentError::other(std::io::Error::other(
                "sign request is for a different session than session-bind",
            )));
        }
        if let (Some(signed), Some(bound)) = (host_key, &self.host_key)
            && {
                let mut buf = Vec::new();
                bound.encode(&mut buf).is_err() || buf != signed
            }
        {
            return Err(AgentError::other(std::io::Error::other(
                "sign request names a different host key than session-bind",
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn userauth(session_id: &[u8], host_key: Option<&[u8]>) -> Vec<u8> {
        let method: &[u8] = if host_key.is_some() {
            b"publickey-hostbound-v00@openssh.com"
        } else {
            b"publickey"
        };
        let mut out = Vec::new();
        session_id.encode(&mut out).unwrap();
        SSH_MSG_USERAUTH_REQUEST.encode(&mut out).unwrap();
        for s in [&b"git"[..], b"ssh-connection", method] {
            s.encode(&mut out).unwrap();
        }
        1u8.encode(&mut out).unwrap();
        b"ssh-ed25519".encode(&mut out).unwrap();
        b"keyblob".encode(&mut out).unwrap();
        if let Some(hk) = host_key {
            hk.encode(&mut out).unwrap();
        }
        out
    }

    #[test]
    fn parses_userauth() {
        assert_eq!(
            parse_userauth(&userauth(b"s1", None)),
            Some((b"s1".to_vec(), None))
        );
        assert_eq!(
            parse_userauth(&userauth(b"s1", Some(b"hk"))),
            Some((b"s1".to_vec(), Some(b"hk".to_vec())))
        );
        assert_eq!(parse_userauth(b"SSHSIG\0\0\0\x03git"), None);
        assert_eq!(parse_userauth(b""), None);
    }
}
