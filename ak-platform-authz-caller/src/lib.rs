//! Who is really asking an authorization prompt: the process chain from a socket peer up to the
//! application it runs in, with code signatures where the platform has them.
//!
//! Everything here is a hint for prompts and the history, not a security
//! boundary: the peer is identified by pid, and a same-user process can fake
//! most of it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::Serialize;
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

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

#[derive(Clone, Debug, Default, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerProcess {
    pub pid: u32,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmdline: String,
    pub signature: Option<CodeSignature>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerApp {
    /// Pid of the app's process in [`Caller::chain`].
    pub pid: u32,
    /// Display name, e.g. `Visual Studio Code`.
    pub name: String,
    /// The `.app` bundle on macOS, the executable elsewhere.
    pub path: PathBuf,
    pub bundle_id: Option<String>,
    /// `data:image/png;base64,…` (macOS only).
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Caller {
    /// The peer first, then each parent up to and including the app.
    pub chain: Vec<CallerProcess>,
    pub app: Option<CallerApp>,
}

impl Caller {
    /// The peer's parent, or the peer itself when it was started directly by
    /// the session (e.g. an app launched from the Finder).
    fn parent(&self) -> Option<&CallerProcess> {
        self.chain.get(1).or(self.chain.first())
    }

    /// Command line of the peer's parent, shown in prompts.
    pub fn parent_cmdline(&self) -> Option<&str> {
        self.parent().map(|p| p.cmdline.as_str())
    }

    /// `<parent exe>:<parent argv0>`, which remembered approvals are keyed by.
    pub fn unique_process_id(&self) -> Option<String> {
        let p = self.parent()?;
        let argv0 = p.cmdline.split(' ').next()?;
        Some(format!("{}:{argv0}", p.exe.as_ref()?.to_string_lossy()))
    }

    /// Blocking: reads the process table and checks code signatures.
    pub fn from_pid(pid: u32) -> Self {
        let Ok(mut sys) = System::new() else {
            return Self::default();
        };
        let mut chain = Vec::new();
        let mut current = Pid::from_u32(pid);
        let mut child_start: Option<u64> = None;
        while chain.len() < MAX_DEPTH {
            let Some(p) = refresh(&mut sys, current) else {
                break;
            };
            let (parent, start) = parent_and_start(current, p);
            // A parent can't be younger than its child; if it is, the real
            // parent exited and its pid was reused. 0 means unknown.
            if start > 0 && child_start.is_some_and(|c| c > 0 && start > c) {
                break;
            }
            let name = p.name().to_string_lossy().into_owned();
            if !chain.is_empty() && (current.as_u32() <= 1 || SESSION_ROOTS.contains(&&*name)) {
                break;
            }
            let exe = p.exe().map(Path::to_path_buf);
            chain.push(CallerProcess {
                pid: current.as_u32(),
                signature: cached_signature(current.as_u32(), start, exe.as_deref()),
                name,
                exe,
                cmdline: p
                    .cmd()
                    .iter()
                    .map(|a| a.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
            child_start = Some(start);
            match parent {
                Some(parent) if parent != current => current = parent,
                _ => break,
            }
        }
        let app = find_app(&chain);
        if let Some(app) = &app {
            chain.truncate(
                chain
                    .iter()
                    .position(|p| p.pid == app.pid)
                    .map_or(chain.len(), |i| i + 1),
            );
        }
        Self { chain, app }
    }
}

/// sysinfo can't read other users' processes on macOS (e.g. the setuid
/// `login` under a terminal), so ask the kernel there.
fn parent_and_start(pid: Pid, p: &Process) -> (Option<Pid>, u64) {
    #[cfg(target_os = "macos")]
    if let Some((ppid, start)) = macos::parent_and_start(pid.as_u32()) {
        return (Some(Pid::from_u32(ppid)), start);
    }
    let _ = pid;
    (p.parent(), p.start_time())
}

/// Icons by bundle, executable or icon name; apps keep asking, and loading
/// one isn't free.
static ICONS: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);

#[allow(dead_code, reason = "no icons on BSDs")]
fn cached_icon(key: &str, load: impl FnOnce() -> Option<String>) -> Option<String> {
    let Ok(mut icons) = ICONS.lock() else {
        return load();
    };
    icons.entry(key.to_string()).or_insert_with(load).clone()
}

/// Signatures by (pid, start time). Every request checks the whole chain, but
/// the shell and terminal above it rarely change.
static SIGNATURES: LazyLock<Mutex<SignatureCache>> = LazyLock::new(Default::default);
type SignatureCache = HashMap<(u32, u64), Option<CodeSignature>>;

fn cached_signature(pid: u32, start: u64, exe: Option<&Path>) -> Option<CodeSignature> {
    // Without a start time a reused pid would hit the wrong entry.
    let Some(mut cache) = SIGNATURES.lock().ok().filter(|_| start > 0) else {
        return signature(pid, exe);
    };
    // ponytail: wholesale clear, an LRU if long-running agents churn pids.
    if cache.len() > 4096 {
        cache.clear();
    }
    cache
        .entry((pid, start))
        .or_insert_with(|| signature(pid, exe))
        .clone()
}

fn refresh(sys: &mut System, pid: Pid) -> Option<&Process> {
    let kind = ProcessRefreshKind::nothing()
        .with_exe(UpdateKind::OnlyIfNotSet)
        .with_cmd(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
    sys.process(pid)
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
    #[allow(unused_mut)]
    let mut app = CallerApp {
        pid: top.pid,
        name: top.name.clone(),
        path: top.exe.clone().unwrap_or_default(),
        bundle_id: None,
        icon: None,
    };
    #[cfg(target_os = "linux")]
    linux::enrich(&mut app);
    #[cfg(windows)]
    {
        let path = app.path.clone();
        if let Some(name) = windows::display_name(&path) {
            app.name = name;
        }
        app.icon = cached_icon(&path.to_string_lossy(), || windows::icon(&path));
    }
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
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: bundle,
        bundle_id: None,
        icon: None,
    }
}

#[cfg(target_os = "macos")]
fn signature(pid: u32, _exe: Option<&Path>) -> Option<CodeSignature> {
    macos::signature(pid)
}

#[cfg(windows)]
fn signature(_pid: u32, exe: Option<&Path>) -> Option<CodeSignature> {
    windows::signature(exe?)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn signature(_pid: u32, _exe: Option<&Path>) -> Option<CodeSignature> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_bundle_skips_nested_helpers() {
        let exe = Path::new(
            "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper",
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
    fn missing_pid_is_empty() {
        let caller = Caller::from_pid(u32::MAX);
        assert!(caller.chain.is_empty());
        assert!(caller.app.is_none());
    }
}

#[cfg(test)]
#[test]
#[ignore]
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
