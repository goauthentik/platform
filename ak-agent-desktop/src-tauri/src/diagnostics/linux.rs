//! NSS and PAM integration, for debugging logins with authentik accounts.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use ak_platform::{client::sysd::Client, paths::SysdSocketID};
use eyre::Result;
use serde::Serialize;

use super::{Check, Status, run, tail};

const NSS_MODULE: &str = "libnss_authentik.so.2";
const PAM_MODULE: &str = "pam_authentik.so";
/// The `nsswitch.conf` databases authentik serves.
const NSS_DATABASES: [&str; 3] = ["passwd", "group", "shadow"];
const PAM_DIR: &str = "/etc/pam.d";
const SYSD_UNIT: &str = "ak-sysd.service";

#[derive(Serialize)]
pub(crate) struct Module {
    /// Where it was found, or `None` when none of the usual places has it.
    path: Option<String>,
    searched: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PamService {
    /// File name in `/etc/pam.d`.
    service: String,
    /// Management groups using `pam_authentik.so`, e.g. `auth`, `session`.
    types: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Directory {
    users: usize,
    groups: usize,
    /// The user running this app is an authentik user.
    current_user_listed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Linux {
    nss_module: Module,
    pam_module: Module,
    /// Sources per authentik database, as `nsswitch.conf` lists them.
    nsswitch: BTreeMap<String, String>,
    /// Only services that use `pam_authentik.so`.
    pam_services: Vec<PamService>,
    directory: Option<Directory>,
    /// `systemctl is-active` for sysd's unit.
    sysd_unit: Option<String>,
    current_user: Option<String>,
    errors: Vec<String>,
}

/// sysd's and authentik Agent's journal for the last 15 minutes, plus PAM's and sshd's
/// (the authpriv facility) with `system`. Users outside `systemd-journal` or `adm` see only
/// their own processes.
pub(crate) async fn logs(system: bool) -> Result<String> {
    let mut args = vec![
        "--no-pager",
        "--output",
        "short-iso",
        "--since",
        "-15min",
        "_SYSTEMD_UNIT=ak-sysd.service",
        "+",
        "_COMM=ak-agent",
        "+",
        "_COMM=ak-agent-desktop",
    ];
    if system {
        args.extend(["+", "SYSLOG_FACILITY=10"]);
    }
    Ok(tail(&run("journalctl", &args).await?))
}

impl Linux {
    pub(crate) async fn gather(checks: &mut Vec<Check>) -> Self {
        let mut errors = Vec::new();
        let nsswitch = match std::fs::read_to_string("/etc/nsswitch.conf") {
            Ok(raw) => parse_nsswitch(&raw),
            Err(e) => {
                errors.push(format!("/etc/nsswitch.conf: {e}"));
                BTreeMap::new()
            }
        };
        let pam_services = match pam_services() {
            Ok(services) => services,
            Err(e) => {
                errors.push(format!("{PAM_DIR}: {e:#}"));
                Vec::new()
            }
        };
        let directory = match directory().await {
            Ok(d) => Some(d),
            Err(e) => {
                errors.push(format!("sysd directory: {e:#}"));
                None
            }
        };
        let me = Self {
            nss_module: Module::find(&lib_dirs(), NSS_MODULE),
            pam_module: Module::find(&security_dirs(), PAM_MODULE),
            nsswitch,
            pam_services,
            directory,
            sysd_unit: run("systemctl", &["is-active", SYSD_UNIT])
                .await
                .ok()
                .map(|s| s.trim().to_owned()),
            current_user: std::env::var("USER").ok(),
            errors,
        };
        me.checks(checks);
        me
    }

    fn checks(&self, checks: &mut Vec<Check>) {
        if let Some(state) = &self.sysd_unit
            && state != "active"
        {
            checks.push(Check::new(
                Status::Error,
                format!("{SYSD_UNIT} is {state}"),
                format!("Start it with `sudo systemctl enable --now {SYSD_UNIT}`."),
            ));
        }

        match &self.nss_module.path {
            None => checks.push(Check::new(
                Status::Warning,
                "NSS module isn't installed",
                "authentik users can't log in to this device until libnss-authentik is installed.",
            )),
            Some(path) => {
                checks.push(Check::new(Status::Ok, "NSS module is installed", path));
                for db in NSS_DATABASES {
                    let sources = self.nsswitch.get(db).map_or("", String::as_str);
                    checks.push(if uses_authentik(sources) {
                        Check::new(
                            Status::Ok,
                            format!("nsswitch looks up {db} in authentik"),
                            format!("{db}: {sources}"),
                        )
                    } else {
                        Check::new(
                            // Without shadow, password logins still work through PAM.
                            if db == "shadow" {
                                Status::Warning
                            } else {
                                Status::Error
                            },
                            format!("nsswitch doesn't look up {db} in authentik"),
                            format!(
                                "Add \"authentik\" to the {db} line of /etc/nsswitch.conf, it \
                                 reads \"{sources}\"."
                            ),
                        )
                    });
                }
                checks.push(match &self.directory {
                    Some(d) => Check::new(
                        Status::Ok,
                        "sysd serves the user directory",
                        format!("{} users, {} groups", d.users, d.groups),
                    ),
                    None => Check::new(
                        Status::Error,
                        "sysd doesn't serve the user directory",
                        "NSS lookups of authentik users fail, see sysd's log.",
                    ),
                });
            }
        }

        match &self.pam_module.path {
            None => checks.push(Check::new(
                Status::Warning,
                "PAM module isn't installed",
                "Logins with authentik credentials need libpam-authentik.",
            )),
            Some(path) => {
                checks.push(Check::new(Status::Ok, "PAM module is installed", path));
                for (kind, what) in [("auth", "authentication"), ("session", "sessions")] {
                    let services: Vec<_> = self
                        .pam_services
                        .iter()
                        .filter(|s| s.types.iter().any(|t| t == kind))
                        .map(|s| s.service.as_str())
                        .collect();
                    checks.push(if services.is_empty() {
                        Check::new(
                            Status::Error,
                            format!("PAM doesn't use authentik for {what}"),
                            format!(
                                "No file in {PAM_DIR} has a \"{kind}\" line with {PAM_MODULE}. \
                                 Run `sudo pam-auth-update` (Debian, Ubuntu) or `sudo authselect \
                                 select authentik` (Fedora, RHEL)."
                            ),
                        )
                    } else {
                        Check::new(
                            Status::Ok,
                            format!("PAM uses authentik for {what}"),
                            services.join(", "),
                        )
                    });
                }
            }
        }
    }
}

impl Module {
    fn find(dirs: &[String], name: &str) -> Self {
        let searched: Vec<_> = dirs.iter().map(|d| format!("{d}/{name}")).collect();
        Self {
            path: searched.iter().find(|p| Path::new(p).exists()).cloned(),
            searched,
        }
    }
}

/// Where the packages install the NSS module, see `vpkg/linux/nss/nfpm.yaml`.
fn lib_dirs() -> Vec<String> {
    let triplet = format!("{}-linux-gnu", std::env::consts::ARCH);
    vec![
        format!("/usr/lib/{triplet}"),
        format!("/lib/{triplet}"),
        "/usr/lib64".to_owned(),
        "/usr/lib".to_owned(),
    ]
}

/// Where PAM loads modules from, see `vpkg/linux/pam/nfpm.yaml`.
fn security_dirs() -> Vec<String> {
    let triplet = format!("{}-linux-gnu", std::env::consts::ARCH);
    vec![
        "/usr/lib/security".to_owned(),
        "/usr/lib64/security".to_owned(),
        format!("/usr/lib/{triplet}/security"),
        format!("/lib/{triplet}/security"),
        "/lib/security".to_owned(),
    ]
}

fn uses_authentik(sources: &str) -> bool {
    sources.split_whitespace().any(|s| s == "authentik")
}

/// The authentik databases' lines of `nsswitch.conf`.
fn parse_nsswitch(raw: &str) -> BTreeMap<String, String> {
    raw.lines()
        .map(|l| l.split_once('#').map_or(l, |(line, _)| line))
        .filter_map(|l| l.split_once(':'))
        .map(|(db, sources)| (db.trim(), sources.trim()))
        .filter(|(db, _)| NSS_DATABASES.contains(db))
        .map(|(db, sources)| (db.to_owned(), sources.to_owned()))
        .collect()
}

/// Management groups that call `pam_authentik.so` in one PAM service file.
fn parse_pam(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|l| l.split_once('#').map_or(l, |(line, _)| line))
        .filter(|l| l.split_whitespace().any(|w| w.ends_with(PAM_MODULE)))
        .filter_map(|l| l.split_whitespace().next())
        // A leading "-" only silences a missing module.
        .map(|t| t.trim_start_matches('-').to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn pam_services() -> Result<Vec<PamService>> {
    let mut services = Vec::new();
    for entry in std::fs::read_dir(PAM_DIR)? {
        let entry = entry?;
        // Unreadable files are skipped, some distributions restrict a few of them.
        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let types = parse_pam(&raw);
        if !types.is_empty() {
            services.push(PamService {
                service: entry.file_name().to_string_lossy().into_owned(),
                types,
            });
        }
    }
    services.sort_by(|a, b| a.service.cmp(&b.service));
    Ok(services)
}

async fn directory() -> Result<Directory> {
    let client = Client::new(SysdSocketID::Default).await?;
    let users = client
        .clone()
        .directory()
        .list_users(())
        .await?
        .into_inner()
        .users;
    let groups = client
        .directory()
        .list_groups(())
        .await?
        .into_inner()
        .groups;
    let current = std::env::var("USER").unwrap_or_default();
    Ok(Directory {
        current_user_listed: users.iter().any(|u| u.name == current),
        users: users.len(),
        groups: groups.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nsswitch() {
        let nss = parse_nsswitch(
            "# comment\npasswd:         files systemd authentik\ngroup: files # authentik\nhosts: \
             files dns\n",
        );
        assert!(uses_authentik(&nss["passwd"]));
        assert!(!uses_authentik(&nss["group"]));
        assert!(!nss.contains_key("hosts"));
    }

    #[test]
    fn parses_pam() {
        let types = parse_pam(
            "auth [success=end default=ignore] pam_authentik.so\n# session optional \
             pam_authentik.so\n-session optional /usr/lib/security/pam_authentik.so\naccount \
             required pam_unix.so\n",
        );
        assert_eq!(types, ["auth", "session"]);
    }
}
