//! Elevation through Negotiate (SSPI).
#![expect(unsafe_code, reason = "SSPI and token FFI")]

use std::ptr;

use tonic::{Status, Streaming};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, SEC_E_OK, SEC_I_CONTINUE_NEEDED},
    Security::{
        Authentication::Identity::{
            ASC_REQ_ALLOCATE_MEMORY, ASC_REQ_CONNECTION, AcceptSecurityContext,
            AcquireCredentialsHandleW, DeleteSecurityContext, FreeCredentialsHandle,
            NEGOSSP_NAME_W, QuerySecurityContextToken, SECBUFFER_TOKEN, SECBUFFER_VERSION,
            SECPKG_CRED_INBOUND, SECURITY_NATIVE_DREP, SecBuffer, SecBufferDesc,
        },
        Credentials::SecHandle,
        GetTokenInformation, IsWellKnownSid, SID_AND_ATTRIBUTES, TOKEN_GROUPS, TokenGroups,
        WinBuiltinAdministratorsSid,
    },
};

use super::Outbound;
use crate::{
    client::elevate::win::take_buffer,
    generated::sys_ctrl::{ElevateRequest, ElevateResponse},
};

/// NTLM takes three messages and Kerberos two; anything longer is not a client.
const MAX_ROUNDS: usize = 8;

/// Accepts a Negotiate authentication from the client and checks that the account is
/// an administrator. The password stays in the client.
pub(super) async fn authenticate(
    first: ElevateRequest,
    mut inbound: Streaming<ElevateRequest>,
    outbound: &Outbound,
) -> Result<Vec<u8>, Status> {
    let mut server = Server::new()?;
    let mut input = first.token;
    for _ in 0..MAX_ROUNDS {
        let (token, done) = server.step(&input)?;
        if done {
            if !server.is_admin()? {
                return Err(Status::permission_denied(
                    "the account is not an administrator",
                ));
            }
            return Ok(token);
        }
        outbound
            .send(Ok(ElevateResponse { token, done: false }))
            .await
            .map_err(|_| Status::cancelled("client ended elevation"))?;
        input = super::next(&mut inbound).await?.token;
    }
    Err(Status::permission_denied("too many authentication rounds"))
}

struct Server {
    cred: SecHandle,
    ctx: Option<SecHandle>,
}

impl Server {
    fn new() -> Result<Self, Status> {
        let mut cred = SecHandle::default();
        // SAFETY: `cred` is a live out-parameter; everything else is null or static.
        unsafe {
            AcquireCredentialsHandleW(
                None,
                NEGOSSP_NAME_W,
                SECPKG_CRED_INBOUND,
                None,
                None,
                None,
                None,
                &raw mut cred,
                None,
            )
        }
        .map_err(|e| Status::internal(format!("AcquireCredentialsHandle: {e}")))?;
        Ok(Self { cred, ctx: None })
    }

    /// Our answer to the client's `input`, and whether authentication is complete.
    fn step(&mut self, input: &[u8]) -> Result<(Vec<u8>, bool), Status> {
        let bad = |e: String| Status::permission_denied(format!("authentication failed: {e}"));
        let mut in_buf = SecBuffer {
            cbBuffer: u32::try_from(input.len()).map_err(|e| bad(e.to_string()))?,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: input.as_ptr().cast_mut().cast(),
        };
        let in_desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &raw mut in_buf,
        };
        let mut out_buf = SecBuffer {
            cbBuffer: 0,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: ptr::null_mut(),
        };
        let mut out_desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &raw mut out_buf,
        };
        let mut ctx = SecHandle::default();
        let mut attrs = 0_u32;
        // SAFETY: every pointer is to a live local or field; SSPI only reads the input
        // token and allocates the output one, which `take_buffer` frees.
        let status = unsafe {
            AcceptSecurityContext(
                Some(&raw const self.cred),
                self.ctx.as_ref().map(ptr::from_ref),
                Some(&raw const in_desc),
                ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_CONNECTION,
                SECURITY_NATIVE_DREP,
                Some(&raw mut ctx),
                Some(&raw mut out_desc),
                &raw mut attrs,
                None,
            )
        };
        if status == SEC_E_OK || status == SEC_I_CONTINUE_NEEDED {
            self.ctx = Some(ctx);
        }
        let out = take_buffer(&out_buf).map_err(|e| bad(e.to_string()))?;
        if status == SEC_E_OK {
            Ok((out, true))
        } else if status == SEC_I_CONTINUE_NEEDED {
            Ok((out, false))
        } else {
            Err(bad(windows::core::Error::from_hresult(status).to_string()))
        }
    }

    /// Whether the authenticated account is in Administrators. A local administrator's
    /// network logon is UAC-filtered, which leaves the group in the token for deny only,
    /// so that counts too: the client proved it holds an administrator's credentials.
    fn is_admin(&self) -> Result<bool, Status> {
        let ctx = self
            .ctx
            .as_ref()
            .ok_or_else(|| Status::internal("no security context"))?;
        let mut raw = ptr::null_mut();
        // SAFETY: `ctx` is a complete context; `raw` a live out-parameter.
        unsafe { QuerySecurityContextToken(ctx, &raw mut raw) }
            .map_err(|e| Status::internal(format!("QuerySecurityContextToken: {e}")))?;
        let token = HANDLE(raw);
        // SAFETY: `token` was just opened for us and is closed right after.
        let admin = unsafe { has_admin_group(token) };
        // SAFETY: as above.
        let _ = unsafe { CloseHandle(token) };
        Ok(admin)
    }
}

/// # Safety
/// `token` must be an open token with `TOKEN_QUERY` access.
unsafe fn has_admin_group(token: HANDLE) -> bool {
    let mut len = 0_u32;
    // SAFETY: a size query; `len` is a live out-parameter.
    let _ = unsafe { GetTokenInformation(token, TokenGroups, None, 0, &raw mut len) };
    let Ok(bytes) = usize::try_from(len) else {
        return false;
    };
    // u64s to satisfy TOKEN_GROUPS' alignment.
    let mut buf = vec![0_u64; bytes.div_ceil(8)];
    // SAFETY: `buf` holds at least `len` bytes.
    if unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            Some(buf.as_mut_ptr().cast()),
            len,
            &raw mut len,
        )
    }
    .is_err()
    {
        return false;
    }
    // SAFETY: GetTokenInformation filled `buf` with a TOKEN_GROUPS whose `Groups` array
    // holds `GroupCount` entries.
    let groups: &[SID_AND_ATTRIBUTES] = unsafe {
        let header = &*buf.as_ptr().cast::<TOKEN_GROUPS>();
        let Ok(count) = usize::try_from(header.GroupCount) else {
            return false;
        };
        std::slice::from_raw_parts(header.Groups.as_ptr(), count)
    };
    groups
        .iter()
        // SAFETY: each `Sid` points into `buf`, which is alive.
        .any(|g| unsafe { IsWellKnownSid(g.Sid, WinBuiltinAdministratorsSid) }.as_bool())
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: both handles were acquired above and are released once.
        unsafe {
            if let Some(ctx) = &self.ctx {
                let _ = DeleteSecurityContext(ctx);
            }
            let _ = FreeCredentialsHandle(&raw const self.cred);
        }
    }
}
