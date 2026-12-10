//! Calling app's name and icon from its freedesktop `.desktop` entry.

use std::{
    collections::HashMap,
    fs,
    os::fd::{AsRawFd as _, OwnedFd},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use base64::Engine as _;

use super::CallerApp;

/// Icons bigger than this aren't worth shipping to the UI.
const MAX_ICON_BYTES: u64 = 512 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
struct DesktopEntry {
    id: String,
    name: Option<String>,
    icon: Option<String>,
    exec: Option<String>,
}

/// Whether `pidfd` still refers to a live process with `pid`. A pidfd never
/// follows a reused pid, so this pins the peer exactly.
#[expect(unsafe_code, reason = "pidfd_send_signal syscall")]
pub(crate) fn pidfd_is_running(pidfd: &OwnedFd, pid: u32) -> bool {
    let fd = pidfd.as_raw_fd();
    // Signal 0 only checks: ESRCH once the process is gone, EPERM if it is
    // alive but another user's.
    // SAFETY: `fd` is an open pidfd borrowed for the call; signal 0 with no siginfo and no
    // flags only checks for existence and has no side effects.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd,
            0_i32,
            std::ptr::null::<libc::siginfo_t>(),
            0_i32,
        )
    };
    if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) {
        return false;
    }
    // The pid the pidfd refers to, in our namespace; -1 once it exited.
    fs::read_to_string(format!("/proc/self/fdinfo/{fd}"))
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|l| l.strip_prefix("Pid:"))
                .and_then(|p| p.trim().parse::<i64>().ok())
        })
        == Some(i64::from(pid))
}

/// Name, icon and desktop file id from the app's `.desktop` entry, found by
/// its systemd unit or else by `Exec=`.
pub(crate) fn enrich(mut app: CallerApp) -> CallerApp {
    let entry = desktop_id_from_cgroup(app.pid)
        .and_then(|id| load_entry(&id))
        .or_else(|| find_by_exec_cached(&app.path));
    let Some(entry) = entry else { return app };
    if let Some(name) = entry.name {
        app.name = name;
    }
    app.icon = entry
        .icon
        .as_deref()
        .and_then(|i| super::cached_icon(i, || icon_data_url(i)));
    app.bundle_id = Some(entry.id);
    app
}

/// `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, plus the flatpak and snap export
/// dirs, which a user service's environment doesn't always include.
fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
        .into_iter()
        .collect();
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').map(PathBuf::from));
    if let Some(h) = &home {
        dirs.push(h.join(".local/share/flatpak/exports/share"));
    }
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs.push("/var/lib/snapd/desktop".into());
    dirs.dedup();
    dirs
}

/// Launchers put apps in a systemd unit named after the desktop file id
/// (`app[-<launcher>]-<id>[@<rand>].service`, `app[-<launcher>]-<id>-<rand>.scope`,
/// or an `app-<id>.slice`), see the XDG/systemd desktop environment spec.
fn desktop_id_from_cgroup(pid: u32) -> Option<String> {
    let cgroup = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    path.rsplit('/')
        .flat_map(unit_candidates)
        .find(|id| entry_path(id).is_some())
}

fn unit_candidates(unit: &str) -> Vec<String> {
    let Some(rest) = unit.strip_prefix("app-") else {
        return vec![];
    };
    let rest = rest.replace("\\x2d", "-");
    let rest = if let Some(r) = rest.strip_suffix(".scope") {
        // The trailing `-<random>` isn't part of the id.
        r.rsplit_once('-').map_or(r, |(id, _)| id).to_owned()
    } else if let Some(r) = rest.strip_suffix(".service") {
        r.split('@').next().unwrap_or(r).to_owned()
    } else if let Some(r) = rest.strip_suffix(".slice") {
        r.to_owned()
    } else {
        return vec![];
    };
    // With or without a leading `<launcher>-`.
    let mut out = vec![rest.clone()];
    if let Some((_, id)) = rest.split_once('-') {
        out.push(id.to_owned());
    }
    out
}

fn entry_path(id: &str) -> Option<PathBuf> {
    data_dirs()
        .into_iter()
        .map(|d| d.join("applications").join(format!("{id}.desktop")))
        .find(|p| p.is_file())
}

fn load_entry(id: &str) -> Option<DesktopEntry> {
    parse_entry(id, &fs::read_to_string(entry_path(id)?).ok()?)
}

fn parse_entry(id: &str, contents: &str) -> Option<DesktopEntry> {
    let mut entry = DesktopEntry {
        id: id.to_owned(),
        ..Default::default()
    };
    let (mut in_main, mut seen_main) = (false, false);
    for line in contents.lines().map(str::trim) {
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            seen_main |= in_main;
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_main) else {
            continue;
        };
        let value = Some(value.trim().to_owned());
        match key.trim() {
            "Name" => entry.name = value,
            "Icon" => entry.icon = value,
            "Exec" => entry.exec = value,
            _ => {}
        }
    }
    seen_main.then_some(entry)
}

/// The program `Exec=` runs, without quotes, `env FOO=bar` or field codes.
fn exec_program(exec: &str) -> Option<&str> {
    exec.split_whitespace()
        .map(|t| t.trim_matches('"'))
        .find(|t| *t != "env" && !t.contains('='))
}

/// Desktop file ids by executable; scanning every entry is the slow part.
static BY_EXEC: LazyLock<Mutex<HashMap<PathBuf, Option<String>>>> = LazyLock::new(Default::default);

fn find_by_exec_cached(exe: &Path) -> Option<DesktopEntry> {
    let id = BY_EXEC
        .lock()
        .ok()?
        .entry(exe.to_path_buf())
        .or_insert_with(|| find_by_exec(exe).map(|e| e.id))
        .clone()?;
    load_entry(&id)
}

fn find_by_exec(exe: &Path) -> Option<DesktopEntry> {
    let exe_name = exe.file_name()?.to_str()?;
    for dir in data_dirs() {
        let Ok(files) = fs::read_dir(dir.join("applications")) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(entry) = fs::read_to_string(&path)
                .ok()
                .and_then(|c| parse_entry(id, &c))
            else {
                continue;
            };
            let matches = entry
                .exec
                .as_deref()
                .and_then(exec_program)
                .is_some_and(|p| {
                    p == exe.to_string_lossy()
                        || Path::new(p).file_name().is_some_and(|f| f == exe_name)
                });
            if matches {
                return Some(entry);
            }
        }
    }
    None
}

// hicolor and pixmaps only, not the user's current icon theme;
// every app must install into hicolor, so this finds nearly all of them.
fn icon_path(icon: &str) -> Option<PathBuf> {
    const SIZES: &[&str] = &["128x128", "256x256", "64x64", "96x96", "48x48", "scalable"];
    if icon.starts_with('/') {
        return Some(PathBuf::from(icon)).filter(|p| p.is_file());
    }
    let dirs = data_dirs();
    for dir in &dirs {
        for size in SIZES {
            for ext in ["png", "svg"] {
                let p = dir.join(format!("icons/hicolor/{size}/apps/{icon}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    dirs.iter()
        .flat_map(|d| ["png", "svg"].map(|ext| d.join(format!("pixmaps/{icon}.{ext}"))))
        .find(|p| p.is_file())
}

fn icon_data_url(icon: &str) -> Option<String> {
    let path = icon_path(icon)?;
    if fs::metadata(&path).ok()?.len() > MAX_ICON_BYTES {
        return None;
    }
    let mime = match path.extension()?.to_str()? {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => return None,
    };
    let bytes = fs::read(path).ok()?;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names() {
        assert_eq!(
            unit_candidates("app-gnome-org.gnome.Terminal-12345.scope"),
            ["gnome-org.gnome.Terminal", "org.gnome.Terminal"]
        );
        assert_eq!(
            unit_candidates("app-org.gnome.Terminal.slice"),
            ["org.gnome.Terminal"]
        );
        assert_eq!(
            unit_candidates("app-flatpak-org.mozilla.firefox@1234.service"),
            ["flatpak-org.mozilla.firefox", "org.mozilla.firefox"]
        );
        assert_eq!(
            unit_candidates("app-my\\x2dtool-42.scope"),
            ["my-tool", "tool"]
        );
        assert!(unit_candidates("session-2.scope").is_empty());
    }

    #[test]
    fn parses_main_group_only() {
        let e = parse_entry(
            "code",
            "[Desktop Entry]\nName=Visual Studio Code\nExec=/usr/share/code/code \
             %F\nIcon=vscode\n\n[Desktop Action new-window]\nName=New Window\n",
        )
        .expect("failed to parse entry");
        assert_eq!(e.name.as_deref(), Some("Visual Studio Code"));
        assert_eq!(e.icon.as_deref(), Some("vscode"));
        assert_eq!(
            e.exec.as_deref().and_then(exec_program),
            Some("/usr/share/code/code")
        );
        assert!(parse_entry("x", "Name=nope").is_none());
    }

    #[test]
    fn exec_program_skips_env() {
        assert_eq!(
            exec_program("env FOO=1 \"/opt/app/bin\" %U"),
            Some("/opt/app/bin")
        );
    }
}
