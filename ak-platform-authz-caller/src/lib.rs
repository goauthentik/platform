//! Who is really asking an authorization prompt: the process chain from a socket peer up to the
//! application it runs in, with code signatures where the platform has them.
//!
//! Everything here is a hint for prompts and the history, not a security
//! boundary: a same-user process can fake most of it. The peer is pinned by
//! its audit token (macOS) or pidfd (Linux), each parent link by kernel
//! unique ids (macOS) or start time.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
#[cfg(target_os = "linux")]
use std::{os::fd::OwnedFd, sync::Arc};

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub use crate::ai_agent::{AiAgent, AiAgentEvidence};

mod ai_agent;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Hard cap on how far up the tree we walk.
const MAX_DEPTH: usize = 64;

/// Processes that own the user's session rather than being an app in it. The
/// walk stops below them, so the process under one is the calling app.
const SESSION_ROOTS: &[&str] = &[
    "launchd",
    "systemd",
    "init",
    "explorer.exe",
    "services.exe",
    "svchost.exe",
    "wininit.exe",
];

/// Interactive shells, by process name; see [`Caller::user_command`].
const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "tcsh",
    "csh",
    "nu",
    "elvish",
    "xonsh",
    "pwsh",
    "pwsh.exe",
    "powershell.exe",
    "cmd.exe",
];

/// The process on the other end of a socket, pinned as precisely as the
/// platform allows.
#[derive(Clone, Debug, Default)]
pub struct Peer {
    pub pid: u32,
    /// macOS `LOCAL_PEERTOKEN`: the pid plus its version.
    pub audit_token: Option<[u32; 8]>,
    /// Linux `SO_PEERPIDFD` (6.5+): refers to exactly this process, never to
    /// a later process that reuses its pid.
    #[cfg(target_os = "linux")]
    pub pidfd: Option<Arc<OwnedFd>>,
}

impl Peer {
    /// A peer known only by its pid.
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            ..Default::default()
        }
    }
}

/// Code signature of a process or its executable.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSignature {
    /// The signature checks out (macOS: the running code; Windows: the file).
    pub valid: bool,
    /// macOS signing identifier, e.g. `com.microsoft.VSCode`.
    pub identifier: Option<String>,
    /// macOS team identifier, e.g. `UBF8T346G9`.
    pub team_id: Option<String>,
    /// Subject of the leaf signing certificate, e.g.
    /// `Developer ID Application: Microsoft Corporation (UBF8T346G9)`.
    pub signer: Option<String>,
}

/// One process in [`Caller::chain`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerProcess {
    pub pid: u32,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmdline: String,
    pub signature: Option<CodeSignature>,
    /// uid on unix, SID on Windows.
    pub user_id: Option<String>,
    /// Account name, `DOMAIN\user` on Windows.
    pub user: Option<String>,
}

/// The application a request came from.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerApp {
    /// Pid of the app's process in [`Caller::chain`].
    pub pid: u32,
    /// Display name, e.g. `Visual Studio Code`.
    pub name: String,
    /// The `.app` bundle on macOS, the executable elsewhere.
    pub path: PathBuf,
    pub bundle_id: Option<String>,
    /// `data:image/png;base64,…`, or an SVG data URL on Linux.
    pub icon: Option<String>,
}

/// Who is behind a socket peer, see the crate docs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Caller {
    /// The peer first, then each parent up to and including the app.
    pub chain: Vec<CallerProcess>,
    pub app: Option<CallerApp>,
    /// Why the chain can't be relied on, e.g. the peer exited while we
    /// looked or a pid was reused. The chain stops where it went wrong.
    pub unverified: Option<String>,
    /// The chain's real parent exited and the session root adopted it, e.g.
    /// a background job of a closed shell (macOS only).
    pub detached: bool,
    /// The AI coding agent the request runs under, if any.
    pub ai_agent: Option<AiAgent>,
}

impl Caller {
    /// The peer's parent, or the peer itself when it was started directly by
    /// the session (e.g. an app launched from the Finder).
    fn parent(&self) -> Option<&CallerProcess> {
        self.chain.get(1).or_else(|| self.chain.first())
    }

    /// Command line of the peer's parent, shown in prompts.
    pub fn parent_cmdline(&self) -> Option<&str> {
        self.parent().map(|p| p.cmdline.as_str())
    }

    /// What remembered approvals are keyed by: the app a request comes from, and the
    /// AI agent session running in it, so approving the terminal doesn't extend to an
    /// agent working in it. A signed app is its team and bundle id, which a lookalike
    /// can't copy; anything else its bundle or executable path. `None` when the chain
    /// can't be relied on, so nothing is remembered for it.
    pub fn approval_key(&self) -> Option<String> {
        if self.unverified.is_some() || self.detached {
            return None;
        }
        let app = self.app.as_ref()?;
        let team = self
            .chain
            .iter()
            .find(|p| p.pid == app.pid)
            .and_then(|p| p.signature.as_ref())
            .filter(|s| s.valid)
            .and_then(|s| s.team_id.as_deref());
        let mut key = match (team, &app.bundle_id) {
            (Some(team), Some(bundle_id)) => format!("{team}/{bundle_id}"),
            _ => app.path.to_string_lossy().into_owned(),
        };
        if let Some(agent) = &self.ai_agent {
            // Without a session id, each agent process is its own session.
            let session = agent
                .session
                .clone()
                .or_else(|| agent.pid.map(|p| p.to_string()))
                .unwrap_or_default();
            key = format!("{key} agent:{}:{session}", agent.name);
        }
        Some(key)
    }

    /// What the user ran to cause the request, e.g. `git` for a `git push` that runs `ssh`:
    /// the process right below the outermost shell, or the peer if there's no shell.
    pub fn user_command(&self) -> Option<&CallerProcess> {
        let shell = self.chain.iter().rposition(|p| {
            SHELLS.contains(&p.name.trim_start_matches('-').to_lowercase().as_str())
        });
        match shell {
            Some(i) if i > 0 => self.chain.get(i - 1),
            _ => self.chain.first(),
        }
    }

    /// Blocking: reads the process table and checks code signatures.
    pub fn from_pid(pid: u32) -> Self {
        Self::from_peer(&Peer::new(pid))
    }

    /// Like [`Caller::from_pid`], checked against the exact process that
    /// connected when the peer carries an audit token or pidfd.
    pub fn from_peer(peer: &Peer) -> Self {
        let (pid, audit_token) = (peer.pid, peer.audit_token);
        let mut caller = Self::default();
        let Ok(mut sys) = System::new() else {
            return caller;
        };
        if !peer_is_current(peer) {
            caller.unverified = Some(PEER_CHANGED.into());
        }

        let mut current = pid;
        let mut child: Option<Ident> = None;
        while caller.chain.len() < MAX_DEPTH {
            let Some(p) = refresh(&mut sys, Pid::from_u32(current)) else {
                // sysinfo can't always read the session root (launchd on CI runners), but
                // whether it adopted the chain only takes the kernel's ids.
                if current <= 1
                    && child
                        .as_ref()
                        .is_some_and(|c| adopted(&ident(current, None), c))
                {
                    caller.detached = true;
                }
                break;
            };
            let id = ident(current, Some(p));
            let name = p.name().to_string_lossy().into_owned();
            let is_root = child.is_some() && (current <= 1 || SESSION_ROOTS.contains(&&*name));
            if let Some(c) = &child
                && (if is_root {
                    adopted(&id, c)
                } else {
                    !is_parent(&id, c)
                })
            {
                if is_root {
                    caller.detached = true;
                } else {
                    caller.unverified.get_or_insert_with(|| {
                        format!("pid {current} isn't the process that started its child")
                    });
                }
                break;
            }
            if is_root {
                break;
            }
            let exe = p.exe().map(Path::to_path_buf);
            // Only the peer has a token; the rest are pinned by their ids.
            let token = audit_token.filter(|_| caller.chain.is_empty());
            caller.chain.push(CallerProcess {
                pid: current,
                signature: cached_signature(current, &id, token, exe.as_deref()),
                user: id.user_id.as_deref().and_then(cached_user_name),
                user_id: id.user_id.clone(),
                name,
                exe,
                cmdline: p
                    .cmd()
                    .iter()
                    .map(|a| a.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
            match id.parent {
                Some(parent) if parent != current => current = parent,
                _ => break,
            }
            child = Some(id);
        }

        // The peer could have exited (and its pid been reused) while we looked.
        if caller.unverified.is_none() && !peer_is_current(peer) {
            caller.unverified = Some(PEER_CHANGED.into());
        }
        let env = caller
            .chain
            .first()
            .map_or_default(|p| environ(&mut sys, Pid::from_u32(p.pid)));
        caller.ai_agent = ai_agent::detect(&caller.chain, &|name| ai_agent::env_var(&env, name));
        caller.app = find_app(&caller.chain);
        if let Some(app) = &caller.app {
            let end = caller.chain.iter().position(|p| p.pid == app.pid);
            caller
                .chain
                .truncate(end.map_or(caller.chain.len(), |i| i + 1));
        }
        caller
    }
}

const PEER_CHANGED: &str = "the process that connected has exited or changed";

/// What the kernel says about one process.
#[derive(Default)]
struct Ident {
    parent: Option<u32>,
    /// Seconds since the epoch, 0 if unknown.
    start: u64,
    /// macOS: never-reused kernel id of the process and of its parent. Once an
    /// orphan execs, the latter is its adopter's.
    unique_id: Option<u64>,
    parent_unique_id: Option<u64>,
    /// macOS: version of the pid, and of the original parent's pid at fork time,
    /// which survives adoption and exec.
    pid_version: Option<i32>,
    orig_parent_pid_version: Option<i32>,
    user_id: Option<String>,
}

#[cfg(target_os = "macos")]
fn ident(pid: u32, p: Option<&Process>) -> Ident {
    macos::ident(pid, p)
}

#[cfg(not(target_os = "macos"))]
fn ident(_pid: u32, p: Option<&Process>) -> Ident {
    let Some(p) = p else {
        return Ident::default();
    };
    Ident {
        parent: p.parent().map(Pid::as_u32),
        start: p.start_time(),
        unique_id: None,
        parent_unique_id: None,
        pid_version: None,
        orig_parent_pid_version: None,
        #[cfg(unix)]
        user_id: p.user_id().map(|u| (**u).to_string()),
        #[cfg(windows)]
        user_id: p.user_id().map(|u| u.to_string()),
    }
}

/// Whether `parent` is the process that started `child`, as far as we can
/// tell: by unique id on macOS, else a parent can't be younger than its child.
/// Whether the session root `root` adopted `child` after its real parent exited.
/// Only for the root: a parent that execs after forking also changes its version.
fn adopted(root: &Ident, child: &Ident) -> bool {
    match (child.orig_parent_pid_version, root.pid_version) {
        (Some(orig), Some(root)) => orig != root,
        _ => !is_parent(root, child),
    }
}

fn is_parent(parent: &Ident, child: &Ident) -> bool {
    match (child.parent_unique_id, parent.unique_id) {
        (Some(want), Some(got)) => want == got,
        _ => parent.start == 0 || child.start == 0 || parent.start <= child.start,
    }
}

/// Whether `peer.pid` still is the process that connected. Without a token
/// or pidfd there's nothing to compare against.
#[cfg(target_os = "macos")]
fn peer_is_current(peer: &Peer) -> bool {
    // audit_token_t: val[5] is the pid, val[7] its version (bumped on exec
    // and pid reuse).
    peer.audit_token
        .is_none_or(|t| t[5] == peer.pid && macos::pid_version(peer.pid) == Some(t[7]))
}

#[cfg(target_os = "linux")]
fn peer_is_current(peer: &Peer) -> bool {
    peer.pidfd
        .as_deref()
        .is_none_or(|fd| linux::pidfd_is_running(fd, peer.pid))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn peer_is_current(_peer: &Peer) -> bool {
    true
}

/// Icons by bundle, executable or icon name; apps keep asking, and loading
/// one isn't free.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
static ICONS: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn cached_icon(key: &str, load: impl FnOnce() -> Option<String>) -> Option<String> {
    let Ok(mut icons) = ICONS.lock() else {
        return load();
    };
    icons.entry(key.to_owned()).or_insert_with(load).clone()
}

/// Signatures by (pid, unique id or start time). Every request checks the
/// whole chain, but the shell and terminal above it rarely change.
static SIGNATURES: LazyLock<Mutex<SignatureCache>> = LazyLock::new(Default::default);

/// Entries keep the lookup count they were last used at; exited processes
/// are never looked up again, so they age out.
#[derive(Default)]
struct SignatureCache {
    lookups: u64,
    entries: HashMap<(u32, u64), (u64, Option<CodeSignature>)>,
}

/// Size at which [`SIGNATURES`] drops everything not used in the last
/// `MAX_SIGNATURES / 2` lookups.
const MAX_SIGNATURES: usize = 4096;

fn cached_signature(
    pid: u32,
    id: &Ident,
    token: Option<[u32; 8]>,
    exe: Option<&Path>,
) -> Option<CodeSignature> {
    let key = (pid, id.unique_id.unwrap_or(id.start));
    // Without either a reused pid would hit the wrong entry. A token names one exact
    // process, which may not be the one `key` describes (e.g. a stale token), and the
    // peer is new on nearly every request anyway.
    let Some(mut cache) = SIGNATURES
        .lock()
        .ok()
        .filter(|_| key.1 > 0 && token.is_none())
    else {
        return signature(pid, token, exe);
    };
    cached_signature_in(&mut cache, key, token, exe)
}

fn cached_signature_in(
    cache: &mut SignatureCache,
    key: (u32, u64),
    token: Option<[u32; 8]>,
    exe: Option<&Path>,
) -> Option<CodeSignature> {
    let pid = key.0;
    cache.lookups += 1;
    let now = cache.lookups;
    if cache.entries.len() >= MAX_SIGNATURES {
        let cutoff = now.saturating_sub(u64::try_from(MAX_SIGNATURES / 2).unwrap_or(u64::MAX));
        cache.entries.retain(|_, (used, _)| *used > cutoff);
    }
    let (used, sig) = cache
        .entries
        .entry(key)
        .or_insert_with(|| (now, signature(pid, token, exe)));
    *used = now;
    sig.clone()
}

/// Account names by user id; few users, many lookups.
static USERS: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);

fn cached_user_name(user_id: &str) -> Option<String> {
    let Ok(mut users) = USERS.lock() else {
        return user_name(user_id);
    };
    users
        .entry(user_id.to_owned())
        .or_insert_with(|| user_name(user_id))
        .clone()
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "getpwuid_r FFI")]
fn user_name(user_id: &str) -> Option<String> {
    let uid: libc::uid_t = user_id.parse().ok()?;
    // SAFETY: `passwd` is plain C data for which all-zero is a valid value.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let mut buf: Vec<libc::c_char> = vec![0; 4096];
    // SAFETY: all pointers are valid for the call and `buf.len()` is `buf`'s real size.
    let rc =
        unsafe { libc::getpwuid_r(uid, &raw mut pw, buf.as_mut_ptr(), buf.len(), &raw mut out) };
    if rc != 0_i32 || out.is_null() || pw.pw_name.is_null() {
        return None;
    }
    // SAFETY: on success `pw_name` is a NUL-terminated string inside `buf`, which is alive.
    let name = unsafe { std::ffi::CStr::from_ptr(pw.pw_name) };
    Some(name.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn user_name(user_id: &str) -> Option<String> {
    windows::account_name(user_id)
}

fn refresh(sys: &mut System, pid: Pid) -> Option<&Process> {
    let kind = ProcessRefreshKind::nothing()
        .with_exe(UpdateKind::OnlyIfNotSet)
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_user(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
    sys.process(pid)
}

/// The environment of `pid`, which agents mark the commands they run with. Only
/// readable for the user's own processes.
fn environ(sys: &mut System, pid: Pid) -> Vec<std::ffi::OsString> {
    let kind = ProcessRefreshKind::nothing().with_environ(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
    sys.process(pid).map_or_default(|p| p.environ().to_vec())
}

/// The outermost `.app` bundle an executable lives in (helpers are nested in
/// their app's `Contents/Frameworks`).
fn outer_bundle(exe: &Path) -> Option<PathBuf> {
    let s = exe.to_str()?;
    let end = s.find(".app/")? + ".app".len();
    Some(PathBuf::from(&s[..end]))
}

fn find_app(chain: &[CallerProcess]) -> Option<CallerApp> {
    // macOS: the outermost process running from an app bundle.
    if let Some((p, bundle)) = chain
        .iter()
        .rev()
        .find_map(|p| Some((p, outer_bundle(p.exe.as_deref()?)?)))
    {
        return Some(app_from_bundle(p.pid, bundle));
    }
    // Elsewhere, or a detached macOS chain (e.g. under tmux): the top process.
    let top = chain.last()?;
    let app = CallerApp {
        pid: top.pid,
        name: top.name.clone(),
        path: top.exe.clone().unwrap_or_default(),
        bundle_id: None,
        icon: None,
    };
    #[cfg(target_os = "linux")]
    let app = linux::enrich(app);
    #[cfg(windows)]
    let app = windows::enrich(app);
    Some(app)
}

#[cfg(target_os = "macos")]
fn app_from_bundle(pid: u32, bundle: PathBuf) -> CallerApp {
    macos::app(pid, bundle)
}

#[cfg(not(target_os = "macos"))]
fn app_from_bundle(pid: u32, bundle: PathBuf) -> CallerApp {
    CallerApp {
        pid,
        name: bundle
            .file_stem()
            .map_or_default(|s| s.to_string_lossy().into_owned()),
        path: bundle,
        bundle_id: None,
        icon: None,
    }
}

#[cfg(target_os = "macos")]
fn signature(pid: u32, token: Option<[u32; 8]>, _exe: Option<&Path>) -> Option<CodeSignature> {
    macos::signature(pid, token)
}

#[cfg(windows)]
fn signature(_pid: u32, _token: Option<[u32; 8]>, exe: Option<&Path>) -> Option<CodeSignature> {
    windows::signature(exe?)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn signature(_pid: u32, _token: Option<[u32; 8]>, _exe: Option<&Path>) -> Option<CodeSignature> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_bundle_skips_nested_helpers() {
        let exe = Path::new(
            "/Applications/Visual Studio Code.app/Contents/Frameworks/Code \
             Helper.app/Contents/MacOS/Code Helper",
        );
        assert_eq!(
            outer_bundle(exe),
            Some(PathBuf::from("/Applications/Visual Studio Code.app"))
        );
        assert_eq!(outer_bundle(Path::new("/usr/bin/ssh")), None);
    }

    #[test]
    fn own_chain() {
        let caller = Caller::from_pid(std::process::id());
        let me = caller.chain.first().expect("chain starts at the peer");
        assert_eq!(me.pid, std::process::id());
        assert!(me.exe.is_some());
        let app = caller.app.expect("some ancestor is the app");
        assert_eq!(caller.chain.last().map(|p| p.pid), Some(app.pid));
        #[cfg(target_os = "macos")]
        assert!(me.signature.is_some(), "test binaries are ad-hoc signed");
    }

    #[test]
    fn records_the_user() {
        let caller = Caller::from_pid(std::process::id());
        let me = caller.chain.first().expect("chain starts at the peer");
        #[cfg(unix)]
        assert_eq!(
            me.user_id.as_deref(),
            Some(unsafe { libc::geteuid() }.to_string().as_str())
        );
        assert!(me.user.as_deref().is_some_and(|u| !u.is_empty()));
    }

    #[test]
    fn user_command_is_below_the_outermost_shell() {
        let caller = |names: &[&str]| Caller {
            chain: names
                .iter()
                .zip(1..)
                .map(|(name, pid)| CallerProcess {
                    pid,
                    name: (*name).to_owned(),
                    exe: None,
                    cmdline: String::new(),
                    signature: None,
                    user_id: None,
                    user: None,
                })
                .collect(),
            ..Default::default()
        };
        let command = |names: &[&str]| caller(names).user_command().map(|p| p.name.clone());
        let git = Some("git".to_owned());
        assert_eq!(command(&["ssh", "git", "-zsh", "login", "iTerm2"]), git);
        // A script run from the shell is what the user ran, not the shell inside it.
        assert_eq!(
            command(&["ssh", "bash", "deploy", "zsh", "Terminal"]),
            Some("deploy".to_owned())
        );
        assert_eq!(
            command(&["ssh", "Code Helper", "Electron"]),
            Some("ssh".to_owned())
        );
        assert_eq!(command(&["zsh", "iTerm2"]), Some("zsh".to_owned()));
        assert_eq!(command(&[]), None);
    }

    #[test]
    fn adoption_by_original_parent() {
        let root = Ident {
            pid_version: Some(7),
            unique_id: Some(1),
            ..Default::default()
        };
        // Once an orphan execs, its parent unique id is the adopter's; only the
        // original parent's pid version still tells.
        let child = |orig| Ident {
            parent_unique_id: Some(1),
            orig_parent_pid_version: Some(orig),
            ..Default::default()
        };
        assert!(!adopted(&root, &child(7)), "started by launchd");
        assert!(adopted(&root, &child(1234)), "orphaned");
    }

    #[test]
    fn approvals_are_per_app_and_agent_session() {
        let process = |pid, team: Option<&str>| CallerProcess {
            pid,
            name: String::new(),
            exe: None,
            cmdline: String::new(),
            signature: Some(CodeSignature {
                valid: true,
                team_id: team.map(str::to_owned),
                ..Default::default()
            }),
            user_id: None,
            user: None,
        };
        let caller = |team, agent: Option<AiAgent>| Caller {
            chain: vec![process(9, None), process(5, team)],
            app: Some(CallerApp {
                pid: 5,
                name: "iTerm".to_owned(),
                path: PathBuf::from("/Applications/iTerm.app"),
                bundle_id: Some("com.googlecode.iterm2".to_owned()),
                icon: None,
            }),
            ai_agent: agent,
            ..Default::default()
        };
        let key = |c: Caller| c.approval_key();
        assert_eq!(
            key(caller(Some("H7V7XYVQ7D"), None)).as_deref(),
            Some("H7V7XYVQ7D/com.googlecode.iterm2")
        );
        // A bundle id alone can be copied; the path can't be shared.
        assert_eq!(
            key(caller(None, None)).as_deref(),
            Some("/Applications/iTerm.app")
        );
        let agent = |session: Option<&str>| AiAgent {
            name: "Claude Code".to_owned(),
            pid: Some(7),
            session: session.map(str::to_owned),
            evidence: AiAgentEvidence::Env,
            vendor_signed: None,
        };
        assert_eq!(
            key(caller(Some("T"), Some(agent(Some("s1"))))).as_deref(),
            Some("T/com.googlecode.iterm2 agent:Claude Code:s1")
        );
        assert_eq!(
            key(caller(Some("T"), Some(agent(None)))).as_deref(),
            Some("T/com.googlecode.iterm2 agent:Claude Code:7")
        );
        let mut unverified = caller(Some("T"), None);
        unverified.unverified = Some("changed".to_owned());
        assert_eq!(key(unverified), None);
        let mut detached = caller(Some("T"), None);
        detached.detached = true;
        assert_eq!(key(detached), None);
    }

    #[test]
    fn parent_links() {
        let id = |unique_id, parent_unique_id, start| Ident {
            unique_id,
            parent_unique_id,
            start,
            ..Default::default()
        };
        assert!(is_parent(&id(Some(5), None, 0), &id(Some(9), Some(5), 0)));
        assert!(!is_parent(&id(Some(6), None, 0), &id(Some(9), Some(5), 0)));
        // Without unique ids: a parent can't be younger than its child.
        assert!(is_parent(&id(None, None, 10), &id(None, None, 20)));
        assert!(!is_parent(&id(None, None, 30), &id(None, None, 20)));
        assert!(
            is_parent(&id(None, None, 0), &id(None, None, 20)),
            "unknown start"
        );
    }

    #[cfg(target_os = "macos")]
    fn own_token(version: u32) -> [u32; 8] {
        [0, 0, 0, 0, 0, std::process::id(), 0, version]
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn own_token_verifies() {
        let version = macos::pid_version(std::process::id()).expect("own pid version");
        let caller = Caller::from_peer(&Peer {
            audit_token: Some(own_token(version)),
            ..Peer::new(std::process::id())
        });
        assert!(caller.unverified.is_none(), "{:?}", caller.unverified);
        assert!(!caller.detached);
        assert!(caller.chain.len() > 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stale_token_is_unverified() {
        let version = macos::pid_version(std::process::id()).expect("own pid version");
        let caller = Caller::from_peer(&Peer {
            audit_token: Some(own_token(version.wrapping_add(1))),
            ..Peer::new(std::process::id())
        });
        assert_eq!(caller.unverified.as_deref(), Some(PEER_CHANGED));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn orphan_is_detached() {
        // sh starts a background sleep and exits; launchd adopts the sleep.
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 5 >/dev/null 2>&1 & echo $!"])
            .output()
            .expect("run sh");
        let pid: u32 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .expect("pid");
        // The child may not have exec'd sleep yet.
        let mut sys = System::new().expect("process table");
        for _ in 0..100 {
            if refresh(&mut sys, Pid::from_u32(pid)).is_some_and(|p| p.name() == "sleep") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            sys = System::new().expect("process table");
        }
        let caller = Caller::from_pid(pid);
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        assert!(caller.detached, "{caller:?}");
        assert!(caller.unverified.is_none(), "{:?}", caller.unverified);
    }

    #[cfg(target_os = "linux")]
    fn pidfd_open(pid: u32) -> Arc<OwnedFd> {
        use std::os::fd::FromRawFd as _;
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        assert!(fd >= 0, "pidfd_open: {}", std::io::Error::last_os_error());
        Arc::new(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pidfd_pins_the_peer() {
        let me = std::process::id();
        let ok = Caller::from_peer(&Peer {
            pidfd: Some(pidfd_open(me)),
            ..Peer::new(me)
        });
        assert!(ok.unverified.is_none(), "{:?}", ok.unverified);

        // A pidfd of an exited child no longer matches.
        let mut child = std::process::Command::new("true").spawn().expect("spawn");
        let fd = pidfd_open(child.id());
        child.wait().expect("wait");
        let gone = Caller::from_peer(&Peer {
            pidfd: Some(fd),
            ..Peer::new(child.id())
        });
        assert_eq!(gone.unverified.as_deref(), Some(PEER_CHANGED));
    }

    #[test]
    fn signature_cache_keeps_recent_entries() {
        let mut cache = SignatureCache::default();
        // A pid that doesn't exist, so nothing is really checked.
        let mut look_up = |start| cached_signature_in(&mut cache, (u32::MAX, start), None, None);
        // Fill past the cap with one entry that's looked up again and again.
        for start in 1..=MAX_SIGNATURES as u64 + 10 {
            look_up(start);
            look_up(1);
        }
        assert!(cache.entries.len() <= MAX_SIGNATURES / 2 + 10);
        assert!(cache.entries.contains_key(&(u32::MAX, 1)));
        assert!(!cache.entries.contains_key(&(u32::MAX, 2)));
    }

    #[test]
    fn missing_pid_is_empty() {
        let caller = Caller::from_pid(u32::MAX);
        assert!(caller.chain.is_empty());
        assert!(caller.app.is_none());
    }

    #[test]
    #[ignore = "prints the chain of $CALLER_PID"]
    fn dump_parent_chain() {
        let pid = std::env::var("CALLER_PID")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(std::process::id);
        let mut c = Caller::from_pid(pid);
        if let Some(app) = c.app.as_mut() {
            if let (Some(dir), Some(i)) = (std::env::var_os("CALLER_ICON_DIR"), &app.icon) {
                let _ = std::fs::write(Path::new(&dir).join("caller-icon.b64"), i);
            }
            app.icon = app
                .icon
                .as_ref()
                .map(|i| format!("{}… ({} bytes)", &i[..40], i.len()));
        }
        println!("{c:#?}");
    }
}
