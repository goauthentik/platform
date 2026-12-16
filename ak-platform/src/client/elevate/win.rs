//! Negotiate (SSPI) client with credentials from the Windows credential dialog.
#![expect(unsafe_code, reason = "SSPI and CredUI FFI")]

use std::ptr;

use eyre::{Result, bail};
use tonic::transport::Channel;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, SEC_E_OK, SEC_I_CONTINUE_NEEDED},
        Graphics::Gdi::HBITMAP,
        Security::{
            Authentication::Identity::{
                AcquireCredentialsHandleW, DeleteSecurityContext, FreeContextBuffer,
                FreeCredentialsHandle, ISC_REQ_ALLOCATE_MEMORY, ISC_REQ_CONNECTION,
                InitializeSecurityContextW, NEGOSSP_NAME_W, SECBUFFER_TOKEN, SECBUFFER_VERSION,
                SECPKG_CRED_OUTBOUND, SECURITY_NATIVE_DREP, SSPIPFC_NO_CHECKBOX, SecBuffer,
                SecBufferDesc, SspiFreeAuthIdentity, SspiPromptForCredentialsW,
            },
            Credentials::{CREDUI_INFOW, SecHandle},
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use super::Exchange;
use crate::generated::sys_ctrl::system_ctrl_client::SystemCtrlClient;

/// The dialog and SSPI calls block, and the context stays on one thread.
pub(super) async fn elevate(ctrl: SystemCtrlClient<Channel>, prompt: String) -> Result<()> {
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut client = Client::prompt(&prompt)?;
        let (token, mut more) = client.step(None)?;
        rt.block_on(async {
            // We showed the prompt, sysd doesn't.
            let mut exchange = Exchange::start(ctrl, token, String::new()).await?;
            loop {
                let res = exchange.next().await?;
                if res.done {
                    return Ok(());
                }
                if !more {
                    bail!("sysd asked for another round after authentication finished");
                }
                let (token, next) = client.step(Some(&res.token))?;
                more = next;
                exchange.send(token).await?;
            }
        })
    })
    .await?
}

const DEFAULT_PROMPT: &str =
    "Enter the credentials of an administrator to change the domains this device is joined to.";

struct Client {
    cred: SecHandle,
    ctx: Option<SecHandle>,
}

impl Client {
    /// Shows the credential dialog with `message` (empty for the default) and acquires
    /// a Negotiate handle for the account.
    fn prompt(message: &str) -> Result<Self> {
        let message = HSTRING::from(if message.is_empty() {
            DEFAULT_PROMPT
        } else {
            message
        });
        let info = CREDUI_INFOW {
            cbSize: u32::try_from(size_of::<CREDUI_INFOW>())?,
            hwndParent: HWND::default(),
            pszMessageText: PCWSTR(message.as_ptr()),
            pszCaptionText: w!("authentik"),
            hbmBanner: HBITMAP::default(),
        };
        let mut identity: *mut core::ffi::c_void = ptr::null_mut();
        // SAFETY: `info`, `message` and `identity` are live locals; the other strings
        // are static.
        let err = unsafe {
            SspiPromptForCredentialsW(
                w!("authentik"),
                Some((&raw const info).cast()),
                0,
                NEGOSSP_NAME_W,
                None,
                &raw mut identity,
                None,
                SSPIPFC_NO_CHECKBOX,
            )
        };
        if err == ERROR_CANCELLED.0 {
            bail!("the administrator dialog was cancelled");
        }
        if err != 0 {
            bail!("credential dialog failed: {err}");
        }
        let mut cred = SecHandle::default();
        // SAFETY: `identity` came from SspiPromptForCredentialsW and is freed right
        // after; `cred` is a live out-parameter.
        let acquired = unsafe {
            AcquireCredentialsHandleW(
                PCWSTR::null(),
                NEGOSSP_NAME_W,
                SECPKG_CRED_OUTBOUND,
                None,
                Some(identity.cast_const()),
                None,
                None,
                &raw mut cred,
                None,
            )
        };
        // SAFETY: allocated by SspiPromptForCredentialsW, not used after this.
        unsafe {
            SspiFreeAuthIdentity(Some(identity.cast_const()));
        }
        acquired?;
        Ok(Self { cred, ctx: None })
    }

    /// Our next token, and whether sysd still has to answer it before we're done.
    fn step(&mut self, input: Option<&[u8]>) -> Result<(Vec<u8>, bool)> {
        let mut in_buf = SecBuffer {
            cbBuffer: u32::try_from(input.map_or(0, <[u8]>::len))?,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: input.map_or(ptr::null_mut(), |i| i.as_ptr().cast_mut().cast()),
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
            InitializeSecurityContextW(
                Some(&raw const self.cred),
                self.ctx.as_ref().map(ptr::from_ref),
                None,
                ISC_REQ_ALLOCATE_MEMORY | ISC_REQ_CONNECTION,
                0,
                SECURITY_NATIVE_DREP,
                input.map(|_| ptr::from_ref(&in_desc)),
                0,
                Some(&raw mut ctx),
                Some(&raw mut out_desc),
                &raw mut attrs,
                None,
            )
        };
        if status == SEC_E_OK || status == SEC_I_CONTINUE_NEEDED {
            self.ctx = Some(ctx);
        }
        let out = take_buffer(&out_buf)?;
        if status == SEC_E_OK {
            Ok((out, false))
        } else if status == SEC_I_CONTINUE_NEEDED {
            Ok((out, true))
        } else {
            Err(windows::core::Error::from_hresult(status).into())
        }
    }
}

/// Copies out and frees a token SSPI allocated.
pub fn take_buffer(buf: &SecBuffer) -> Result<Vec<u8>> {
    if buf.pvBuffer.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: SSPI allocated `cbBuffer` bytes at `pvBuffer`.
    let out = unsafe {
        std::slice::from_raw_parts(buf.pvBuffer.cast::<u8>(), usize::try_from(buf.cbBuffer)?)
    }
    .to_vec();
    // SAFETY: allocated by SSPI with *_REQ_ALLOCATE_MEMORY, not used after this.
    unsafe { FreeContextBuffer(buf.pvBuffer) }?;
    Ok(out)
}

impl Drop for Client {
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
