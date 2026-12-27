use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    ops::Add as _,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ak_platform::{net::server::creds::ProcCredentials, string::PlatformString};
pub use ak_platform_authz_caller::{Caller, CallerApp, CallerProcess, Peer};
use eyre::{self, Result, WrapErr as _, bail};
use tonic::Status;

use crate::sys::AuthorizationRequest;

type MessageFn = dyn (Fn(&Caller) -> Result<PlatformString>) + Send + Sync;
type UidFn = dyn (Fn(&Caller) -> Result<String>) + Send + Sync;

pub mod grpc;
pub mod sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Read the user's account information.
    WhoAmI,
    /// Hand out the agent's own session token.
    CurrentToken,
    /// Hand out a token for another application.
    TokenExchange,
    /// Log in to an SSH host.
    SshLogin,
    /// A generic approval for a service the caller names.
    Authorize,
}

/// The authentik account a prompt asks to use, shown by prompts that can show it.
#[derive(Clone, Debug, Default)]
pub struct PromptAccount {
    /// Name of the agent profile.
    pub profile: String,
    pub username: String,
    pub authentik_url: String,
}

pub struct AuthorizeAction {
    operation: Operation,
    message: Box<MessageFn>,
    scope: String,
    uid: Option<Box<UidFn>>,
    timeout_success: Duration,
    timeout_denied: Duration,
    creds: Option<ProcCredentials>,
    action: &'static str,
    target: String,
    custom_prompt: bool,
    account: Option<PromptAccount>,
    details: Vec<AuthDetail>,
    note: Option<String>,
}

struct AuthState {
    exp: Instant,
    success: bool,
}

/// Earlier answers by operation and cache key. An answer only stands in for prompts of its own
/// operation, since another operation's polkit action may have a stricter rule.
static LAST_AUTH_MAP: LazyLock<Mutex<HashMap<(Operation, String), AuthState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const HISTORY_SIZE: usize = 100;

static HISTORY: Mutex<VecDeque<AuthRecord>> = Mutex::new(VecDeque::new());

/// Held while a prompt is shown.
static PROMPTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthOutcome {
    Allowed,
    Denied,
    Failed,
}

impl From<bool> for AuthOutcome {
    fn from(success: bool) -> Self {
        if success { Self::Allowed } else { Self::Denied }
    }
}

/// A labelled fact about a request, e.g. the host and command a remote sudo is for.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AuthDetail {
    pub label: Cow<'static, str>,
    pub value: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRecord {
    /// Milliseconds since the unix epoch.
    pub time: u64,
    pub action: &'static str,
    /// Application, service or host access was requested for.
    pub target: String,
    pub pid: i64,
    pub cmdline: Option<String>,
    pub parent_cmdline: Option<String>,
    /// Process chain up to the calling app, with its icon and signatures.
    pub caller: Option<Caller>,
    pub outcome: AuthOutcome,
    /// Answered from an earlier prompt's result.
    pub cached: bool,
    /// What the requester said about the request, see [`AuthorizeActionBuilder::with_detail`].
    pub details: Vec<AuthDetail>,
    /// Agent profile the request was for, if known.
    pub profile: Option<String>,
}

/// Recent authorization decisions of this process, newest first.
pub fn history() -> Vec<AuthRecord> {
    HISTORY
        .lock()
        .map_or_default(|h| h.iter().cloned().collect())
}

/// Who is behind the socket peer `creds` describes; empty when it can't be looked up.
pub async fn caller_of(creds: &ProcCredentials) -> Result<Caller> {
    let peer = u32::try_from(creds.pid()).ok().map(|pid| Peer {
        audit_token: creds.audit_token(),
        #[cfg(target_os = "linux")]
        pidfd: creds.pidfd(),
        ..Peer::new(pid)
    });
    Ok(
        tokio::task::spawn_blocking(move || peer.as_ref().map(Caller::from_peer))
            .await
            .wrap_err("caller lookup panicked")?
            .unwrap_or_default(),
    )
}

/// Shows a prompt whose answer is neither remembered nor recorded. Waits for an open one like
/// [`AuthorizeAction::prompt`] does.
pub async fn test_prompt(req: AuthorizationRequest) -> Result<bool> {
    let _prompting = PROMPTING.lock().await;
    sys::prompt(req).await
}

impl AuthorizeAction {
    pub fn build(operation: Operation) -> AuthorizeActionBuilder {
        AuthorizeActionBuilder {
            operation,
            message: None,
            scope: String::new(),
            uid: None,
            timeout_success: Duration::ZERO,
            timeout_denied: Duration::ZERO,
            creds: None,
            action: "",
            target: String::new(),
            custom_prompt: false,
            account: None,
            details: Vec::new(),
            note: None,
        }
    }

    pub fn timeout(&self, status: bool) -> Duration {
        if status {
            self.timeout_success
        } else {
            self.timeout_denied
        }
    }

    #[tracing::instrument(skip(self), fields(operation = ?self.operation, key))]
    pub async fn prompt(self, creds: ProcCredentials) -> Result<bool> {
        let caller = caller_of(&creds).await?;
        let key = self.cache_key(&caller)?;
        tracing::Span::current().record("key", key.as_deref().unwrap_or("none"));
        tracing::trace!("Checking if we need to authorize");
        if let Some(success) = self.answer_from_cache(&creds, &caller, key.as_deref())? {
            return Ok(success);
        }
        // One prompt at a time: two at once cover each other and cancel each other's Touch
        // ID. The prompt we waited for may have answered this request too.
        let _prompting = PROMPTING.lock().await;
        if let Some(success) = self.answer_from_cache(&creds, &caller, key.as_deref())? {
            return Ok(success);
        }
        let msg = (self.message)(&caller).wrap_err("failed to build authorization message")?;
        tracing::trace!("Prompting for authz");
        let res = match sys::prompt(AuthorizationRequest {
            operation: self.operation,
            msg,
            caller: caller.clone(),
            target: self.target.clone(),
            account: self.account.clone(),
            custom_prompt: self.custom_prompt,
            details: self.details.clone(),
            note: self.note.clone(),
        })
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::trace!("error during authz: {e:?}");
                self.record(&creds, &caller, AuthOutcome::Failed, false);
                return Err(e);
            }
        };

        if let Some(key) = key {
            self.remember_answer(key, res)?;
        }
        tracing::trace!(result = res, "Finished authorization");
        self.record(&creds, &caller, res.into(), false);
        Ok(res)
    }

    /// What answers to this request are remembered by: its scope, the custom uid if
    /// there is one, and the app it comes from. `None` for a caller that can't be relied
    /// on, which is always asked.
    fn cache_key(&self, caller: &Caller) -> Result<Option<String>> {
        let Some(app) = caller.approval_key() else {
            return Ok(None);
        };
        let uid = match &self.uid {
            Some(uid) => uid(caller).wrap_err("failed to resolve authorization UID")?,
            None => String::new(),
        };
        Ok(Some(format!("{}\n{uid}\n{app}", self.scope)))
    }

    /// [`Self::cached_answer`], recorded in the history when there is one.
    fn answer_from_cache(
        &self,
        creds: &ProcCredentials,
        caller: &Caller,
        key: Option<&str>,
    ) -> Result<Option<bool>> {
        let Some(key) = key else {
            return Ok(None);
        };
        let cached = self.cached_answer(key)?;
        if let Some(success) = cached {
            tracing::trace!(cached = success, "Valid last result in cache");
            self.record(creds, caller, success.into(), true);
        }
        Ok(cached)
    }

    /// The still-valid answer an earlier prompt of this operation gave for `key`.
    fn cached_answer(&self, key: &str) -> Result<Option<bool>> {
        let map = match LAST_AUTH_MAP.try_lock() {
            Ok(it) => it,
            Err(e) => bail!("auth cache lock poisoned: {e}"),
        };
        Ok(map
            .get(&(self.operation, key.to_owned()))
            .filter(|v| v.exp >= Instant::now())
            .map(|v| v.success))
    }

    fn remember_answer(&self, key: String, success: bool) -> Result<()> {
        match LAST_AUTH_MAP.try_lock() {
            Ok(mut it) => {
                it.insert(
                    (self.operation, key),
                    AuthState {
                        exp: Instant::now().add(self.timeout(success)),
                        success,
                    },
                );
                Ok(())
            }
            Err(e) => bail!("auth cache lock poisoned: {e}"),
        }
    }

    fn record(&self, creds: &ProcCredentials, caller: &Caller, outcome: AuthOutcome, cached: bool) {
        let record = AuthRecord {
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or_default(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            action: self.action,
            target: self.target.clone(),
            pid: creds.pid(),
            cmdline: caller.chain.first().map(|p| p.cmdline.clone()),
            parent_cmdline: caller.parent_cmdline().map(str::to_owned),
            caller: (!caller.chain.is_empty()).then(|| caller.clone()),
            outcome,
            cached,
            details: self.details.clone(),
            profile: self.account.as_ref().map(|a| a.profile.clone()),
        };
        if let Ok(mut h) = HISTORY.lock() {
            h.truncate(HISTORY_SIZE - 1);
            h.push_front(record);
        }
    }

    pub async fn prompt_grpc(self) -> std::result::Result<(), Status> {
        let Some(creds) = self.creds.clone() else {
            return Err(Status::permission_denied("No credentials"));
        };
        match self.prompt(creds).await {
            Ok(r) => {
                if r {
                    Ok(())
                } else {
                    Err(Status::permission_denied("user denied"))
                }
            }
            Err(e) => Err(Status::from_error(e.into())),
        }
    }
}

pub struct AuthorizeActionBuilder {
    operation: Operation,
    message: Option<Box<MessageFn>>,
    scope: String,
    uid: Option<Box<UidFn>>,
    timeout_success: Duration,
    timeout_denied: Duration,
    creds: Option<ProcCredentials>,
    action: &'static str,
    target: String,
    custom_prompt: bool,
    account: Option<PromptAccount>,
    details: Vec<AuthDetail>,
    note: Option<String>,
}

impl AuthorizeActionBuilder {
    #[must_use]
    pub fn with_message<F>(mut self, msg: F) -> Self
    where
        F: Fn(&Caller) -> Result<PlatformString> + Send + Sync + 'static,
    {
        self.message = Some(Box::new(msg));
        self
    }

    /// What exactly is approved, e.g. an SSH host key or a token audience. Remembered
    /// answers only stand in for the same scope, from the same app (see
    /// [`Caller::approval_key`]).
    #[must_use]
    pub fn with_scope<S: Into<String>>(mut self, scope: S) -> Self {
        self.scope = scope.into();
        self
    }

    /// Narrow remembered answers further than the scope and app, e.g. by a key the
    /// caller chose itself.
    #[must_use]
    pub fn with_uid<F>(mut self, uid: F) -> Self
    where
        F: Fn(&Caller) -> Result<String> + Send + Sync + 'static,
    {
        self.uid = Some(Box::new(uid));
        self
    }

    #[must_use]
    pub fn with_success_timeout(mut self, timeout: Duration) -> Self {
        self.timeout_success = timeout;
        self
    }

    #[must_use]
    pub fn with_denied_timeout(mut self, timeout: Duration) -> Self {
        self.timeout_denied = timeout;
        self
    }

    /// Both timeouts at once, as `(success, denied)`.
    #[must_use]
    pub fn with_timeouts(self, (success, denied): (Duration, Duration)) -> Self {
        self.with_success_timeout(success)
            .with_denied_timeout(denied)
    }

    #[must_use]
    pub fn with_creds(mut self, creds: Option<ProcCredentials>) -> Self {
        self.creds = creds;
        self
    }

    /// What is being authorized, shown in [`history`].
    #[must_use]
    pub fn with_target<S: Into<String>>(mut self, action: &'static str, target: S) -> Self {
        self.action = action;
        self.target = target.into();
        self
    }

    /// Show authentik's own prompt with the requesting app instead of the system dialog
    /// (macOS and Linux only).
    #[must_use]
    pub fn with_custom_prompt(mut self, custom_prompt: bool) -> Self {
        self.custom_prompt = custom_prompt;
        self
    }

    /// The account the request is for, see [`PromptAccount`].
    #[must_use]
    pub fn with_account(mut self, account: Option<PromptAccount>) -> Self {
        self.account = account;
        self
    }

    /// A fact about the request kept in [`history`], e.g. the host a remote sudo runs on.
    /// Usually reported by the requester, so it is shown, never used to decide.
    #[must_use]
    pub fn with_detail<S: Into<String>>(mut self, label: &'static str, value: S) -> Self {
        self.details.push(AuthDetail {
            label: Cow::Borrowed(label),
            value: value.into(),
        });
        self
    }

    /// A caveat the prompt shows below the details, e.g. what approving covers beyond
    /// this request.
    #[must_use]
    pub fn with_note<S: Into<String>>(mut self, note: S) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn build(self) -> Result<AuthorizeAction> {
        let Some(m) = self.message else {
            bail!("Missing message function");
        };
        Ok(AuthorizeAction {
            operation: self.operation,
            message: m,
            scope: self.scope,
            uid: self.uid,
            timeout_success: self.timeout_success,
            timeout_denied: self.timeout_denied,
            creds: self.creds,
            action: self.action,
            target: self.target,
            custom_prompt: self.custom_prompt,
            account: self.account,
            details: self.details,
            note: self.note,
        })
    }

    pub async fn prompt(self, creds: ProcCredentials) -> Result<bool> {
        self.build()?.prompt(creds).await
    }

    pub async fn finish(self) -> std::result::Result<(), Status> {
        self.build()
            .map_err(|e| Status::from_error(e.into()))?
            .prompt_grpc()
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_and_newest_first() -> Result<()> {
        let creds = ProcCredentials::current();
        for i in 0..=HISTORY_SIZE {
            AuthorizeAction::build(Operation::Authorize)
                .with_message(|_| Ok(PlatformString::new()))
                .with_target("test", i.to_string())
                .with_detail("Host", "remote")
                .build()?
                .record(&creds, &Caller::default(), (i % 2 == 0).into(), false);
        }
        let h = history();
        assert_eq!(h.len(), HISTORY_SIZE);
        assert_eq!(h[0].target, HISTORY_SIZE.to_string());
        assert_eq!(h[0].pid, creds.pid());
        assert_eq!(h[0].details[0].label, "Host");
        assert_eq!(h[0].details[0].value, "remote");
        assert!(matches!(h[0].outcome, AuthOutcome::Allowed));
        Ok(())
    }

    #[test]
    fn custom_uid_narrows_the_app_key() -> Result<()> {
        let caller = Caller::from_pid(std::process::id());
        let custom = AuthorizeAction::build(Operation::Authorize)
            .with_message(|_| Ok(PlatformString::new()))
            .with_scope("svc")
            .with_uid(|_| Ok("client-chosen".to_owned()))
            .build()?;
        let by_app = AuthorizeAction::build(Operation::Authorize)
            .with_message(|_| Ok(PlatformString::new()))
            .with_scope("svc")
            .build()?;
        let app = caller
            .approval_key()
            .ok_or_else(|| eyre::eyre!("own process has no approval key"))?;
        assert_eq!(
            custom.cache_key(&caller)?,
            Some(format!("svc\nclient-chosen\n{app}"))
        );
        assert_eq!(by_app.cache_key(&caller)?, Some(format!("svc\n\n{app}")));
        Ok(())
    }

    #[tokio::test]
    async fn approval_only_answers_its_own_operation() -> Result<()> {
        let action = |operation| {
            AuthorizeAction::build(operation)
                // Only reached without a cached answer; failing keeps the test off the OS prompt.
                .with_message(|_| Err(eyre::eyre!("no cached answer")))
                .with_scope("approval-only-answers-its-own-operation")
                .with_success_timeout(Duration::from_secs(60))
                .build()
        };
        // Remember an answer for exactly the key the TokenExchange prompt below uses.
        let caller = Caller::from_pid(std::process::id());
        let key = action(Operation::Authorize)?
            .cache_key(&caller)?
            .ok_or_else(|| eyre::eyre!("own process has no approval key"))?;
        action(Operation::Authorize)?.remember_answer(key.clone(), true)?;
        assert_eq!(
            action(Operation::Authorize)?.cached_answer(&key)?,
            Some(true)
        );
        let res = action(Operation::TokenExchange)?
            .prompt(ProcCredentials::current())
            .await;
        assert!(
            res.is_err(),
            "answered from the Authorize approval: {res:?}"
        );
        Ok(())
    }
}
